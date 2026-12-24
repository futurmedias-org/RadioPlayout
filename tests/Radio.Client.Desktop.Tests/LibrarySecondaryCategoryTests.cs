using System.Net;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Input.Raw;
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
/// Un titre dans plusieurs categories (contrat 1.33) dans la Médiathèque : « Ajouter aussi à… », la marque « AUSSI ICI » dans la categorie
/// secondaire, « Retirer de cette catégorie », le glisser avec Ctrl, la fiche qui liste les categories, et le repli face a un serveur plus ancien.
/// Le mode demonstration sert de magasin.
/// </summary>
public sealed class LibrarySecondaryCategoryTests
{
    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static DemoMediaStore Demo(DemoPost post) => (DemoMediaStore)post.Session.Media;
    private static MediaNodeViewModel Node(MediaLibraryScreenViewModel lib, string label) => lib.Browser.Nodes.First(n => n.IsCategory && n.DisplayLabel == label);

    private static void Show(DemoPost post, MediaLibraryScreenViewModel lib, string category)
    {
        lib.Browser.SelectedNode = Node(lib, category);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(2);
    }

    private static void SelectRows(DemoPost post, params MediaRowViewModel[] rows)
    {
        var grid = post.Find<DataGrid>("Grid")!;
        grid.SelectedItems.Clear();
        foreach (var r in rows) grid.SelectedItems.Add(r);
        post.Tick(2);
    }

    /// <summary>« Ajouter aussi à… » par le menu, la destination choisie au filtre et Entrée.</summary>
    private static void AlsoAddWithPicker(DemoPost post, MediaLibraryScreenViewModel lib, string filter)
    {
        lib.Browser.AlsoAddToCommand.Execute(null);
        post.Tick(5);
        post.Find<TextBox>("FilterBox")!.Text = filter;
        post.Tick(3);
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);
    }

    [AvaloniaFact]
    public async Task Also_add_keeps_the_primary_category_and_the_title_shows_in_both_marked_as_also_here()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var row = lib.Browser.Items.First(r => !r.IsMissing);
        SelectRows(post, row);
        lib.Browser.ShowsSecondaryGestures.Should().BeTrue();
        lib.Browser.AlsoAddToCommand.CanExecute(null).Should().BeTrue();

        lib.Browser.AlsoAddToCommand.Execute(null);
        post.Tick(5);
        var picker = lib.MovePicker!;
        picker.IsAlso.Should().BeTrue();
        picker.Title.Should().StartWith("Ajouter « ").And.EndWith("aussi à…");
        picker.Targets.Should().OnlyContain(t => t.IsCategory, "un dossier se range deja sans rien remplacer");
        picker.Targets.Single(t => t.Target.Id == 3).IsCurrent.Should().BeTrue("Gold est deja sa categorie");
        picker.ConfirmLabel.Should().Be("Ajouter aussi");
        post.Find<TextBox>("FilterBox")!.Text = "Nouveautés";
        post.Tick(3);
        picker.Preview.Should().Contain("aussi à « Nouveautés »").And.Contain("catégorie principale").And.Contain("séparations");
        post.Shot("ajouter-aussi-1600x900", LibraryMoveTests.ShotsDir);
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);

        lib.IsMovePickerOpen.Should().BeFalse();
        var detail = (await demo.DetailAsync(row.Id))!;
        detail.CategoryId.Should().Be(3, "le titre n'est pas deplace");
        detail.SecondaryCategoryIds.Should().Equal(1);
        lib.Browser.MoveNotice.Should().Contain("ajouté aussi à « Nouveautés »").And.Contain("catégorie principale");
        var inGold = lib.Browser.Items.Single(r => r.Id == row.Id);
        inGold.IsSecondaryHere.Should().BeFalse("dans Gold, c'est sa categorie principale");
        inGold.ShowSecondaryCount.Should().BeTrue();
        inGold.SecondaryCountText.Should().Be("+1");
        inGold.CategoryHint.Should().Contain("aussi dans : Nouveautés");
        Node(lib, "Nouveautés").CountText.Should().EndWith("+ 1");
        Node(lib, "Nouveautés").SecondaryCountHint.Should().Contain("aussi dans cette catégorie");

        Show(post, lib, "Nouveautés");
        var there = lib.Browser.Items.Single(r => r.Id == row.Id);
        there.IsSecondaryHere.Should().BeTrue();
        there.CategoryName.Should().Be("Gold", "la colonne dit ou il est range");
        post.Find<DataGrid>("Grid")!.GetVisualDescendants().OfType<TextBlock>().Should().Contain(t => t.Text == "AUSSI ICI" && t.IsEffectivelyVisible, "la marque est ecrite, pas seulement coloree");
        post.Shot("aussi-ici-1600x900", LibraryMoveTests.ShotsDir);
    }

    [AvaloniaFact]
    public async Task Remove_from_this_category_takes_out_only_the_lines_marked_also_here()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var gold = lib.Browser.Items.First(r => !r.IsMissing);
        SelectRows(post, gold);
        AlsoAddWithPicker(post, lib, "Nouveautés");
        Show(post, lib, "Nouveautés");
        var also = lib.Browser.Items.Single(r => r.Id == gold.Id);
        var own = lib.Browser.Items.First(r => !r.IsSecondaryHere);
        lib.Browser.ShowsRemoveFromCategory.Should().BeTrue();
        lib.Browser.RemoveFromCategoryLabel.Should().Be("Retirer de « Nouveautés »");

        SelectRows(post, own);
        lib.Browser.RemoveFromCategoryCommand.CanExecute(null).Should().BeFalse("une ligne rangee ici se deplace, elle ne se retire pas");
        SelectRows(post, also, own);
        lib.Browser.RemoveFromCategoryCommand.CanExecute(null).Should().BeTrue();
        int calls = demo.SecondaryCalls;
        await lib.Browser.RemoveFromCategoryCommand.ExecuteAsync(null);
        post.Tick(5);

        demo.SecondaryCalls.Should().Be(calls + 1);
        (await demo.DetailAsync(gold.Id))!.SecondaryCategoryIds.Should().BeEmpty();
        (await demo.DetailAsync(gold.Id))!.CategoryId.Should().Be(3);
        (await demo.DetailAsync(own.Id))!.CategoryId.Should().Be(1, "la ligne rangee ici n'a pas bouge");
        lib.Browser.Items.Should().NotContain(r => r.Id == gold.Id).And.Contain(r => r.Id == own.Id);
        lib.Browser.MoveNotice.Should().Contain("retiré de « Nouveautés »").And.Contain("reste dans sa catégorie principale").And.Contain("1 élément rangé ici n'a pas bougé");
    }

    [AvaloniaFact]
    public async Task A_drag_with_ctrl_adds_the_category_instead_of_replacing_it()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var rows = lib.Browser.Items.Where(r => !r.IsMissing).Take(2).ToList();
        SelectRows(post, rows.ToArray());
        int moves = demo.MoveCalls, adds = demo.SecondaryCalls;

        var item = TreeItem(post, Node(lib, "Nouveautés"));
        var at = item.TranslatePoint(new Point(item.Bounds.Width / 2, item.Bounds.Height / 2), post.Window)!.Value;
#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11
        var data = new DataObject();
        data.Set(MediaLibraryScreenView.MediaRowsFormat, string.Join(",", rows.Select(r => r.Id)));
        const DragDropEffects Allowed = DragDropEffects.Copy | DragDropEffects.Move;
        post.Window.DragDrop(at, RawDragEventType.DragEnter, data, Allowed, RawInputModifiers.Control);
        post.Window.DragDrop(at, RawDragEventType.DragOver, data, Allowed, RawInputModifiers.Control);
        post.Tick();
        lib.DropHint.Should().Contain("aussi à « Nouveautés »");
        post.Window.DragDrop(at, RawDragEventType.Drop, data, Allowed, RawInputModifiers.Control);
#pragma warning restore CS0618
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);

        demo.MoveCalls.Should().Be(moves, "rien n'est deplace");
        demo.SecondaryCalls.Should().Be(adds + 1, "un geste, un appel");
        foreach (var r in rows)
        {
            var d = (await demo.DetailAsync(r.Id))!;
            d.CategoryId.Should().Be(3);
            d.SecondaryCategoryIds.Should().Equal(1);
        }
        lib.Browser.Items.Select(r => r.Id).Should().Contain(rows.Select(r => r.Id), "les lignes restent dans Gold");
        lib.DefaultDropHint.Should().Contain(MediaLibraryScreenViewModel.AlsoModifierText).And.Contain("elle s'ajoute");

        // Ctrl+Z defait l'ajout, comme un deplacement.
        lib.Browser.UndoLabel.Should().Be("Annuler l'ajout à « Nouveautés »");
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.Z, RawInputModifiers.Control, PhysicalKey.Z, "z");
        post.Tick(10);
        post.Wait(Task.Delay(1));
        foreach (var r in rows) (await demo.DetailAsync(r.Id))!.SecondaryCategoryIds.Should().BeEmpty();
        lib.Browser.Status.Should().Contain("Ajout annulé");
        demo.MoveCalls.Should().Be(moves);
    }

    private static ListBoxItem TreeItem(DemoPost post, MediaNodeViewModel node)
    {
        post.Tick(2);
        var tree = post.Find<ListBox>("Tree")!;
        tree.ScrollIntoView(node);
        post.Tick(3);
        return tree.GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, node));
    }

    [AvaloniaFact]
    public async Task The_sheet_lists_the_categories_and_saving_it_keeps_the_secondary_ones()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var row = lib.Browser.Items.First(r => !r.IsMissing);
        SelectRows(post, row);
        AlsoAddWithPicker(post, lib, "Nouveautés");
        lib.Browser.SelectedItem = lib.Browser.Items.Single(r => r.Id == row.Id);
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.F2, RawInputModifiers.None, PhysicalKey.F2, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(3);
        var sheet = lib.Sheet!;
        sheet.HasSecondaryCategories.Should().BeTrue();
        sheet.SecondaryCategoriesText.Should().Be("Aussi dans : Nouveautés");
        sheet.CategoriesText.Should().Be("Gold (principale), Nouveautés");
        sheet.SummaryText.Should().Contain("Gold (+ Nouveautés)");
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Nouveautés");
        post.Find<ItemsControl>("SecondaryTagList")!.IsEffectivelyVisible.Should().BeTrue();
        post.Shot("fiche-categories-1600x900", LibraryMoveTests.ShotsDir);

        sheet.Comment = "Version radio";
        post.Window.KeyPress(Key.S, RawInputModifiers.Control, PhysicalKey.S, "s");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        sheet.IsDirty.Should().BeFalse();
        (await demo.DetailAsync(row.Id))!.SecondaryCategoryIds.Should().Equal(new[] { 1 }, "la fiche n'efface jamais les categories secondaires");
        sheet.SecondaryCategoriesText.Should().Be("Aussi dans : Nouveautés");
    }


    [AvaloniaFact]
    public async Task Moving_a_title_into_sound_effects_drops_its_music_secondary_categories_and_says_so()
    {
        // Relecture : un titre devenu jingle ne reste pas dans une categorie de musique (une source de musique le tirerait).
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var row = lib.Browser.Items.First(r => !r.IsMissing);
        await demo.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new[] { row.Id }, 1));
        Show(post, lib, "Gold");
        row = lib.Browser.Items.Single(r => r.Id == row.Id);
        (await lib.Browser.MoveRowsAsync(new[] { row }, new MediaMoveTarget(false, 12, "Impacts"))).Should().BeTrue();
        post.Tick(3);
        var d = (await demo.DetailAsync(row.Id))!;
        d.Kind.Should().Be(ItemKind.Jingle);
        d.SecondaryCategoryIds.Should().BeEmpty();
        lib.Browser.MoveNotice.Should().Contain("1 catégorie secondaire retirée").And.Contain("nature");
    }

    [AvaloniaFact]
    public async Task Undoing_an_add_removes_only_what_this_gesture_added()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var rows = lib.Browser.Items.Where(r => !r.IsMissing).Take(2).ToList();
        await demo.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new[] { rows[0].Id }, 1)); // deja la, ajoute par un autre poste
        (await lib.Browser.AlsoAddRowsAsync(rows, new MediaMoveTarget(false, 1, "Nouveautés"))).Should().BeTrue();
        (await demo.DetailAsync(rows[1].Id))!.SecondaryCategoryIds.Should().Equal(1);
        await lib.Browser.UndoLastCommand.ExecuteAsync(null);
        post.Tick(3);
        (await demo.DetailAsync(rows[0].Id))!.SecondaryCategoryIds.Should().Equal(new[] { 1 }, "il y etait avant ce geste : l'annulation n'y touche pas");
        (await demo.DetailAsync(rows[1].Id))!.SecondaryCategoryIds.Should().BeEmpty();
    }

    [AvaloniaFact]
    public async Task Saving_a_sheet_that_changes_the_nature_says_which_secondary_categories_were_dropped()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var row = lib.Browser.Items.First(r => !r.IsMissing);
        await demo.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new[] { row.Id }, 1));
        lib.Browser.SelectedItem = lib.Browser.Items.Single(r => r.Id == row.Id);
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.F2, RawInputModifiers.None, PhysicalKey.F2, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(3);
        var sheet = lib.Sheet!;
        sheet.HasSecondaryCategories.Should().BeTrue();
        sheet.Kind = ItemKind.Jingle;
        await sheet.SaveCommand.ExecuteAsync(null);
        post.Tick(3);
        sheet.HasSecondaryCategories.Should().BeFalse();
        sheet.Status.Should().Contain("Plus dans : Nouveautés").And.Contain("nature");
    }

    [AvaloniaFact]
    public async Task Undoing_a_move_into_sound_effects_drops_the_sound_effect_secondary_added_meanwhile_and_says_so()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        Show(post, lib, "Gold");
        var row = lib.Browser.Items.First(r => !r.IsMissing);
        (await lib.Browser.MoveRowsAsync(new[] { row }, new MediaMoveTarget(false, 12, "Impacts"))).Should().BeTrue();
        await demo.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new[] { row.Id }, 13)); // un autre poste : Foule, des jingles
        await lib.Browser.UndoLastCommand.ExecuteAsync(null);
        post.Tick(3);
        var d = (await demo.DetailAsync(row.Id))!;
        d.Kind.Should().Be(ItemKind.Music);
        d.SecondaryCategoryIds.Should().BeEmpty("redevenu musique, il ne reste pas dans les jingles");
        lib.Browser.Status.Should().Contain("1 catégorie secondaire retirée");
    }
    [AvaloniaFact]
    public async Task Facing_an_older_server_nothing_is_offered_and_a_ctrl_drag_never_moves()
    {
        await using var post = new DemoPost(1600, 900);
        Demo(post).KnowsSecondaryCategories = false;
        var lib = Open(post);
        Show(post, lib, "Gold");
        var row = lib.Browser.Items.First(r => !r.IsMissing);
        SelectRows(post, row);
        lib.Browser.ShowsSecondaryGestures.Should().BeFalse();
        lib.Browser.ShowsRemoveFromCategory.Should().BeFalse();
        lib.Browser.AlsoAddToCommand.CanExecute(null).Should().BeFalse();
        lib.Browser.BuildQuery(0).IncludeSecondary.Should().BeFalse("un serveur plus ancien ne connait que la categorie principale");
        lib.DefaultDropHint.Should().NotContain("s'ajoute)");

        int moves = Demo(post).MoveCalls;
        lib.PreviewDropOnNode(new[] { row }, Node(lib, "Nouveautés"), DateTime.UtcNow, also: true).Should().BeFalse();
        lib.DropHint.Should().Contain("trop ancien");
        (await lib.DropOnNodeAsync(new[] { row }, Node(lib, "Nouveautés"), also: true)).Should().BeFalse();
        Demo(post).MoveCalls.Should().Be(moves, "Ctrl enfonce ne deplace jamais a la place");
        (await Demo(post).DetailAsync(row.Id))!.CategoryId.Should().Be(3);
        lib.Browser.Status.Should().Contain("trop ancien");
    }

    [Fact]
    public async Task The_api_store_asks_for_secondary_categories_only_from_a_1_35_server()
    {
        var old = FakeApiServer.Modern(contract: "1.30");
        using (var api = new ApiClient(new Uri("http://serveur.test/"), handler: old))
        {
            await api.LoginAsync("julie", "secret");
            var store = new ApiMediaStore(api, "RADIO");
            store.HasSecondaryCategories.Should().BeFalse();
            var tooOld = await Assert.ThrowsAsync<NotSupportedException>(() => store.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new long[] { 1 }, 2)));
            tooOld.Message.Should().Contain("trop ancien").And.Contain("1.33");
            old.Requests.Should().NotContain(r => r.PathAndQuery.Contains("/media/categories"), "rien n'est envoye a un serveur qui ne connait pas la route");
        }

        var recent = FakeApiServer.Modern(contract: "1.33", more: (m, p, b) =>
            m == HttpMethod.Post && p.EndsWith("/media/categories", StringComparison.Ordinal) ? FakeApiServer.Ok(new MediaCategoryMembershipResultDto(1, 0, 0, Array.Empty<MediaCategoryRefusalDto>()))
            : m == HttpMethod.Get && p.Contains("/media/page", StringComparison.Ordinal) ? FakeApiServer.Ok(new MediaPageDto(0, 0, new List<MediaItemDto>()))
            : null);
        using (var api = new ApiClient(new Uri("http://serveur.test/"), handler: recent))
        {
            await api.LoginAsync("julie", "secret");
            var store = new ApiMediaStore(api, "RADIO");
            store.HasSecondaryCategories.Should().BeTrue();
            (await store.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new long[] { 1 }, 2, Remove: true))).Changed.Should().Be(1);
            recent.Requests.Last().Body.Should().Contain("\"remove\":true").And.Contain("\"categoryId\":2");
            await store.PageAsync(new MediaQueryDto(CategoryId: 2, IncludeSecondary: true));
            recent.Requests.Last().PathAndQuery.Should().Contain("category=2").And.Contain("secondary=true");
            await store.PageAsync(new MediaQueryDto(CategoryId: 2));
            recent.Requests.Last().PathAndQuery.Should().NotContain("secondary");
        }
    }
}
