using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Les categories du titre a cocher dans la fiche : sous les etiquettes, l'arbre des categories que la nature du titre admet
/// (parents en contexte), une case par categorie. Cocher ajoute une categorie secondaire, decocher la retire, tout de suite (un appel, sans
/// Enregistrer), avec les regles des etiquettes : la principale ne se coche pas (elle est marquee PRINCIPALE), un refus remet la case et se dit,
/// sans reponse la fiche dit « peut-être » et montre ce que la relecture a trouve, en lecture seule l'arbre ne se montre pas et la raison est ecrite.
/// </summary>
public sealed class SheetCategoryChecksTests
{
    public static readonly string ShotsDir = Path.Combine(Path.GetTempPath(), "radio-shots", "cases-categories");

    private static DemoMediaStore Demo(DemoPost post) => (DemoMediaStore)post.Session.Media;

    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static void Show(DemoPost post, MediaLibraryScreenViewModel lib, string category)
    {
        lib.Browser.SelectedNode = lib.Browser.Nodes.First(n => n.IsCategory && n.DisplayLabel == category);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(2);
    }

    /// <summary>Un titre de la categorie <paramref name="category"/>, sa fiche ouverte.</summary>
    private static (MediaLibraryScreenViewModel Lib, MediaDetailViewModel Sheet, long Id) OpenSheet(DemoPost post, string category = "Gold", params int[] secondary)
    {
        var lib = Open(post);
        Show(post, lib, category);
        long id = lib.Browser.Items.First(r => !r.IsMissing).Id;
        foreach (int c in secondary) post.Wait(Demo(post).SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new[] { id }, c)));
        Show(post, lib, category);
        post.Wait(lib.OpenSheetAsync(id));
        Settle(post);
        return (lib, lib.Sheet!, id);
    }

    private static void Settle(DemoPost post, int rounds = 3)
    {
        for (int i = 0; i < rounds; i++) { post.Tick(3); post.Wait(Task.Delay(1)); }
    }

    private static ItemsControl? CheckList(DemoPost post) => post.Find<ItemsControl>("CategoryCheckList");

    private static List<CheckBox> Boxes(DemoPost post) => CheckList(post)?.GetVisualDescendants().OfType<CheckBox>().Where(b => b.IsEffectivelyVisible).ToList() ?? new();

    private static CheckBox Box(DemoPost post, string name) => Boxes(post).Single(b => b.Content as string == name);

    /// <summary>Texte de chaque ligne de l'arbre, dans l'ordre (case ou texte seul).</summary>
    private static List<string> RowTexts(DemoPost post) => CheckList(post)!.GetVisualDescendants().OfType<TextBlock>()
        .Where(t => t.IsEffectivelyVisible && !string.IsNullOrEmpty(t.Text) && t.Text != "PRINCIPALE").Select(t => t.Text!).ToList();

    private static void Click(DemoPost post, Control control)
    {
        control.BringIntoView();
        post.Tick(3);
        var at = control.TranslatePoint(new Point(10, control.Bounds.Height / 2), post.Window)!.Value;
        post.Window.MouseMove(at);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
    }

    [AvaloniaFact]
    public async Task Checking_a_box_adds_the_category_at_once_and_unchecking_removes_it_without_saving()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (lib, sheet, id) = OpenSheet(post, "Gold", 1);

        // Les categories de musique, dans l'ordre de l'arbre ; ni les jingles, ni la pub, ni l'info, ni les tapis.
        CheckList(post).Should().NotBeNull("la fiche montre les categories a cocher");
        CheckList(post)!.IsEffectivelyVisible.Should().BeTrue();
        RowTexts(post).Should().Equal("Émissions spéciales", "Gold", "Club", "Nouveautés", "Récurrents");
        Boxes(post).Select(b => b.Content as string).Should().Equal(new[] { "Émissions spéciales", "Club", "Nouveautés", "Récurrents" }, "la principale ne se coche pas");
        CheckList(post)!.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible && t.Text == "PRINCIPALE").Should().ContainSingle("Gold est marquee PRINCIPALE, en toutes lettres");
        Box(post, "Nouveautés").IsChecked.Should().BeTrue("deja une categorie secondaire");
        Boxes(post).Where(b => b.Content as string != "Nouveautés").Should().OnlyContain(b => b.IsChecked == false);
        AutomationProperties.GetName(Box(post, "Club")).Should().Be("Gold › Club", "le chemin distingue deux homonymes");
        post.Shot("fiche-cases-1600x900", ShotsDir);

        int calls = demo.SecondaryCalls;
        Click(post, Box(post, "Récurrents"));
        Settle(post);

        demo.SecondaryCalls.Should().Be(calls + 1, "un geste, un appel");
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(1, 2);
        Box(post, "Récurrents").IsChecked.Should().BeTrue();
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal(new[] { "Nouveautés", "Récurrents" }, "l'etiquette suit la case");
        sheet.Status.Should().Contain("ajouté aussi à « Récurrents »").And.Contain("garde sa catégorie principale");
        sheet.IsDirty.Should().BeFalse("rien a enregistrer : le geste est parti");
        lib.Browser.Items.Single(r => r.Id == id).SecondaryCountText.Should().Be("+2");

        Click(post, Box(post, "Nouveautés"));
        Settle(post);
        demo.SecondaryCalls.Should().Be(calls + 2);
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(2);
        (await demo.DetailAsync(id))!.CategoryId.Should().Be(3, "la principale ne bouge pas");
        Box(post, "Nouveautés").IsChecked.Should().BeFalse();
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Récurrents");
        sheet.Status.Should().Contain("retiré de « Nouveautés »").And.Contain("reste dans sa catégorie principale");
        sheet.IsDirty.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task A_box_is_checked_and_unchecked_with_the_space_bar_and_keeps_the_focus()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, id) = OpenSheet(post);

        var club = Box(post, "Club");
        club.BringIntoView();
        club.Focus(NavigationMethod.Tab).Should().BeTrue();
        post.Tick(2);
        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Window.KeyRelease(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        Settle(post);
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(4);
        Box(post, "Club").IsChecked.Should().BeTrue();
        Box(post, "Club").IsFocused.Should().BeTrue("la case garde le focus pour la suivante");

        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Window.KeyRelease(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        Settle(post);
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().BeEmpty();
        Box(post, "Club").IsChecked.Should().BeFalse();
        sheet.SecondaryTags.Should().BeEmpty();
    }

    [AvaloniaFact]
    public async Task A_refusal_puts_the_box_back_and_is_written()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, id) = OpenSheet(post);
        // Un autre poste range le titre dans Nouveautés entre-temps : la case est refusee (deja la principale).
        await demo.MoveAsync(new MediaMoveRequest(new[] { id }, CategoryId: 1, Confirmed: true));

        Click(post, Box(post, "Nouveautés"));
        Settle(post);

        sheet.HasError.Should().BeTrue();
        sheet.Status.Should().Contain(MediaCategoryRules.RefusedAlreadyPrimary);
        sheet.SecondaryTags.Should().BeEmpty();
        Boxes(post).Where(b => b.Content as string == "Nouveautés").Should().OnlyContain(b => b.IsChecked == false, "la case revient a l'etat du serveur");
    }

    [AvaloniaFact]
    public async Task A_jingle_sees_only_the_categories_its_nature_admits_with_their_parents_as_context()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, sheet, _) = OpenSheet(post, "Impacts");

        RowTexts(post).Should().Contain(new[] { "Bruitages", "Ambiances", "Foule", "Impacts" }).And.NotContain("Nouveautés").And.NotContain("Gold");
        Boxes(post).Select(b => b.Content as string).Should().Contain("Foule").And.NotContain("Impacts", "Impacts est sa principale");
        AutomationProperties.GetName(Box(post, "Foule")).Should().Be("Bruitages › Ambiances › Foule");
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_classify_there_is_no_box_and_the_reason_is_written()
    {
        await using var post = new DemoPost(1600, 900, role: UserRole.Observer);
        var (_, sheet, _) = OpenSheet(post);
        sheet.CanEditSecondary.Should().BeFalse();
        post.Find<TextBlock>("SecondaryReadOnlyReason")!.IsEffectivelyVisible.Should().BeTrue();
        (CheckList(post) is null || !CheckList(post)!.IsEffectivelyVisible).Should().BeTrue("pas de case qu'on ne pourrait pas cocher");
    }

    [AvaloniaFact]
    public async Task Facing_an_older_server_there_is_no_box_and_the_reason_is_written()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, sheet, _) = OpenSheet(post, "Gold", 1);
        CheckList(post)!.IsEffectivelyVisible.Should().BeTrue();
        Demo(post).KnowsSecondaryCategories = false;
        await sheet.LoadAsync();
        Settle(post);
        sheet.SecondaryReadOnlyReason.Should().Be(MediaBrowserViewModel.SecondaryTooOld);
        CheckList(post)!.IsEffectivelyVisible.Should().BeFalse();
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal(new[] { "Nouveautés" }, "les etiquettes restent lisibles");
    }

    [AvaloniaFact]
    public async Task Without_an_answer_the_box_shows_what_the_reread_found_and_never_says_refused()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var lib = Open(post);
        Show(post, lib, "Gold");
        long id = lib.Browser.Items.First(r => !r.IsMissing).Id;
        var lost = new SheetSecondaryTagsTests.LostAnswerStore(demo) { Apply = true };
        var sheet = new MediaDetailViewModel(lost, id, canEdit: true);
        await sheet.LoadAsync();

        // Le serveur a fait l'ajout mais la reponse se perd : la relecture le confirme, la case reste cochee.
        var nouveautes = sheet.CategoryChecks.Single(c => c.Name == "Nouveautés");
        nouveautes.IsChecked = true;
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(nouveautes);
        sheet.Status.Should().Contain("n'a pas répondu à temps").And.Contain("la fiche relue le confirme").And.NotContain("impossible").And.NotContain("refus");
        sheet.HasError.Should().BeFalse();
        sheet.CategoryChecks.Single(c => c.Name == "Nouveautés").IsChecked.Should().BeTrue();

        // Le retrait ne passe pas et la reponse se perd : la case revient cochee, la fiche dit ce que la relecture montre.
        lost.Apply = false;
        nouveautes = sheet.CategoryChecks.Single(c => c.Name == "Nouveautés");
        nouveautes.IsChecked = false;
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(nouveautes);
        sheet.Status.Should().Contain("n'a pas répondu à temps").And.Contain("toujours dans « Nouveautés »").And.NotContain("impossible");
        sheet.CategoryChecks.Single(c => c.Name == "Nouveautés").IsChecked.Should().BeTrue("la case montre l'etat relu, pas l'etat espere");
    }

    [AvaloniaFact]
    public async Task The_primary_category_has_no_box_and_saving_the_sheet_sends_no_secondary_category()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, id) = OpenSheet(post, "Gold", 4);
        var gold = sheet.CategoryChecks.Single(c => c.Name == "Gold");
        gold.IsPrimary.Should().BeTrue();
        gold.IsCheckable.Should().BeFalse();
        gold.Hint.Should().Contain("catégorie principale");
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(gold);
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(4);

        int calls = demo.SecondaryCalls;
        sheet.Comment = "Version radio";
        await sheet.SaveCommand.ExecuteAsync(null);
        demo.SecondaryCalls.Should().Be(calls, "Enregistrer n'envoie aucune case");
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(4);
        sheet.CategoryChecks.Single(c => c.Name == "Club").IsChecked.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task A_primary_or_a_nature_chosen_but_not_saved_hides_the_boxes_and_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, id) = OpenSheet(post);
        CheckList(post)!.IsEffectivelyVisible.Should().BeTrue();
        var club = sheet.CategoryChecks.Single(c => c.Name == "Club");

        // Club choisi comme principale, pas encore enregistre : cocher Club l'enverrait en secondaire alors que la liste le montre en principale.
        sheet.Category = sheet.Categories.Single(c => c.Name == "Club");
        Settle(post);
        CheckList(post)!.IsEffectivelyVisible.Should().BeFalse("l'arbre suit la principale enregistree : il se cache tant que la nouvelle ne l'est pas");
        var reason = post.Find<TextBlock>("CategoryChecksReason");
        reason.Should().NotBeNull();
        reason!.IsEffectivelyVisible.Should().BeTrue();
        reason.Text.Should().Be("Enregistrez d'abord la nouvelle catégorie principale : les cases suivent la catégorie enregistrée.");
        int calls = demo.SecondaryCalls;
        club.IsChecked = true;
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(club);
        demo.SecondaryCalls.Should().Be(calls, "rien ne part");
        club.IsChecked.Should().BeFalse();

        // Retour a la principale enregistree : l'arbre revient. Une autre nature, non enregistree : meme chose.
        sheet.Category = sheet.Categories.Single(c => c.Name == "Gold");
        Settle(post);
        CheckList(post)!.IsEffectivelyVisible.Should().BeTrue();
        sheet.Kind = ItemKind.Jingle;
        Settle(post);
        CheckList(post)!.IsEffectivelyVisible.Should().BeFalse();
        post.Find<TextBlock>("CategoryChecksReason")!.Text.Should().Be("Enregistrez d'abord la nouvelle nature : les catégories possibles en dépendent.");
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().BeEmpty();
    }

    [AvaloniaFact]
    public async Task When_the_tree_is_rebuilt_the_keyboard_focus_comes_back_to_the_same_box()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, _) = OpenSheet(post);

        var club = Box(post, "Club");
        club.BringIntoView();
        club.Focus(NavigationMethod.Tab).Should().BeTrue();
        post.Tick(2);
        // Une categorie de musique creee ailleurs : l'arbre change de forme et se reconstruit a la relecture.
        await demo.CreateCategoryAsync(new CategoryCreateRequest("ZOUK", "Zouk", ItemKind.Music));
        await sheet.LoadAsync();
        Settle(post);

        Boxes(post).Select(b => b.Content as string).Should().Contain("Zouk");
        var focused = TopLevel.GetTopLevel(post.Window)!.FocusManager!.GetFocusedElement();
        focused.Should().BeOfType<CheckBox>().Which.Content.Should().Be("Club", "le focus revient sur la meme case");
    }
}

