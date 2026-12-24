using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Input.Raw;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Desktop.Design;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Les categories secondaires en etiquettes dans la fiche : une etiquette par categorie secondaire avec son ✕, le champ
/// « + Ajouter une catégorie » et ses propositions (nature admise, chemin du parent), Entrée ou clic pour ajouter, la liste et l'arbre relus, la lecture
/// seule avec sa raison (serveur ancien, droit, hors diffusion), et la reponse perdue (« peut-être », jamais « refusé »). Le mode demonstration sert de magasin.
/// </summary>
public sealed class SheetSecondaryTagsTests
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_TAGS") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "etiquettes");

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

    /// <summary>Un titre de Gold (musique), sa fiche ouverte.</summary>
    private static (MediaLibraryScreenViewModel Lib, MediaDetailViewModel Sheet, long Id) OpenGoldSheet(DemoPost post, params int[] secondary)
    {
        var lib = Open(post);
        Show(post, lib, "Gold");
        long id = lib.Browser.Items.First(r => !r.IsMissing).Id;
        foreach (int c in secondary) post.Wait(Demo(post).SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new[] { id }, c)));
        Show(post, lib, "Gold");
        post.Wait(lib.OpenSheetAsync(id));
        Settle(post);
        return (lib, lib.Sheet!, id);
    }

    private static void Settle(DemoPost post, int rounds = 3)
    {
        for (int i = 0; i < rounds; i++) { post.Tick(3); post.Wait(Task.Delay(1)); }
    }

    private static List<string> TagTexts(DemoPost post) => post.Find<ItemsControl>("SecondaryTagList")!.GetVisualDescendants().OfType<TextBlock>()
        .Where(t => t.IsEffectivelyVisible && !string.IsNullOrEmpty(t.Text)).Select(t => t.Text!).ToList();

    private static List<Button> RemoveButtons(DemoPost post) => post.Find<ItemsControl>("SecondaryTagList")!.GetVisualDescendants().OfType<Button>()
        .Where(b => b.Classes.Contains("tagremove")).ToList();

    [AvaloniaFact]
    public async Task Each_secondary_category_is_a_tag_and_its_cross_removes_it_without_touching_the_primary()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (lib, sheet, id) = OpenGoldSheet(post, 1, 4);

        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Nouveautés", "Club");
        sheet.SecondaryTags[1].Path.Should().Be("Gold › Club", "le chemin distingue deux categories de meme nom");
        sheet.CanEditSecondary.Should().BeTrue();
        sheet.HasSecondaryReadOnlyReason.Should().BeFalse();
        TagTexts(post).Should().Contain(new[] { "Nouveautés", "Club" });
        RemoveButtons(post).Should().HaveCount(2).And.OnlyContain(b => b.IsEffectivelyVisible && b.Command != null);
        sheet.SummaryText.Should().Contain("Gold (+ Nouveautés, Club)");
        post.Shot("fiche-etiquettes-1600x900", ShotsDir);

        int calls = demo.SecondaryCalls;
        // Le ✕ de « Nouveautés », clique comme a l'ecran.
        var cross = RemoveButtons(post).First(b => ReferenceEquals(b.DataContext, sheet.SecondaryTags[0]));
        cross.Command!.Execute(cross.CommandParameter);
        Settle(post);

        demo.SecondaryCalls.Should().Be(calls + 1, "un geste, un appel");
        var d = (await demo.DetailAsync(id))!;
        d.SecondaryCategoryIds.Should().Equal(4);
        d.CategoryId.Should().Be(3, "la categorie principale ne bouge pas");
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Club");
        sheet.Status.Should().Contain("retiré de « Nouveautés »").And.Contain("reste dans sa catégorie principale");
        sheet.HasError.Should().BeFalse();
        sheet.IsDirty.Should().BeFalse("le geste est parti au serveur : rien a enregistrer");
        // La liste et l'arbre suivent : « +1 » sur la ligne, plus de titre « aussi » dans Nouveautés.
        lib.Browser.Items.Single(r => r.Id == id).SecondaryCountText.Should().Be("+1");
        lib.Browser.Nodes.First(n => n.IsCategory && n.DisplayLabel == "Nouveautés").CountText.Should().NotContain("+");
        lib.Browser.SelectedItem!.Id.Should().Be(id, "la ligne reste choisie");
    }

    [AvaloniaFact]
    public async Task The_add_field_proposes_only_the_categories_the_nature_admits_with_the_parent_path_and_enter_adds_the_first()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (lib, sheet, id) = OpenGoldSheet(post, 1);

        var box = post.Find<TextBox>("SecondaryAddBox")!;
        box.IsEffectivelyVisible.Should().BeTrue();
        box.Watermark.Should().Be("+ Ajouter une catégorie");
        box.Focus();
        post.Tick(3);
        sheet.IsSecondaryFieldFocused.Should().BeTrue();
        sheet.IsSuggesting.Should().BeTrue("le focus ouvre la liste, meme sans frappe");
        // Un titre de musique rangé dans Gold, déjà dans Nouveautés : ni Gold, ni Nouveautés, ni les jingles, la pub, l'info ou les tapis.
        sheet.CategorySuggestions.Select(s => s.Name).Should().Equal("Émissions spéciales", "Club", "Récurrents");
        sheet.CategorySuggestions.Single(s => s.Name == "Club").ParentText.Should().Be("dans Gold");
        sheet.SelectedSuggestion.Should().BeNull("sans frappe, rien n'est choisi d'avance");

        foreach (char ch in "rec") post.Window.KeyTextInput(ch.ToString());
        post.Tick(3);
        sheet.NewSecondaryText.Should().Be("rec");
        sheet.CategorySuggestions.Select(s => s.Name).Should().Equal("Récurrents");
        sheet.SelectedSuggestion!.Name.Should().Be("Récurrents");
        post.Find<Border>("SuggestionPanel")!.IsEffectivelyVisible.Should().BeTrue();
        post.Shot("fiche-etiquettes-ajout-1600x900", ShotsDir);
        ThemeApplier.Apply(ThemeApplyTests.NightOrange());
        ThemeApplier.Redraw(post.Window);
        post.Tick(4);
        post.Shot("fiche-etiquettes-ajout-theme-1600x900", ShotsDir);
        ThemeApplier.Apply(ThemeGuard.OriginPalette);
        ThemeApplier.Redraw(post.Window);
        post.Tick(2);

        int calls = demo.SecondaryCalls;
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        Settle(post);

        demo.SecondaryCalls.Should().Be(calls + 1);
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(1, 2);
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Nouveautés", "Récurrents");
        sheet.NewSecondaryText.Should().BeEmpty("le champ est pret pour la suivante");
        sheet.Status.Should().Contain("ajouté aussi à « Récurrents »").And.Contain("garde sa catégorie principale");
        lib.IsSheetOpen.Should().BeTrue("Entrée dans le champ n'a rien d'autre a faire");
        lib.Browser.Items.Single(r => r.Id == id).SecondaryCountText.Should().Be("+2");

        // ↓ parcourt les propositions, Entrée ajoute la choisie ; Échap efface la frappe sans fermer la fiche.
        box.IsFocused.Should().BeTrue("le champ garde le focus pour la suivante");
        sheet.CategorySuggestions.Select(s => s.Name).Should().Equal("Émissions spéciales", "Club");
        post.Window.KeyPress(Key.Down, RawInputModifiers.None, PhysicalKey.ArrowDown, null);
        post.Window.KeyPress(Key.Down, RawInputModifiers.None, PhysicalKey.ArrowDown, null);
        post.Tick(2);
        sheet.SelectedSuggestion!.Name.Should().Be("Club");
        sheet.SelectedSuggestion.IsSelected.Should().BeTrue();
        sheet.CategorySuggestions[0].IsSelected.Should().BeFalse();
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        Settle(post);
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Nouveautés", "Récurrents", "Club");
        post.Window.KeyTextInput("x");
        post.Tick(2);
        sheet.HasNoSuggestion.Should().BeTrue();
        sheet.NoSuggestionText.Should().Contain("« x »");
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(2);
        sheet.NewSecondaryText.Should().BeEmpty();
        lib.IsSheetOpen.Should().BeTrue("la premiere Échap efface la frappe");
    }

    [AvaloniaFact]
    public async Task A_click_on_a_proposal_adds_it_and_two_homonyms_are_told_apart_by_their_parent()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var lib = Open(post);
        await demo.CreateCategoryAsync(new CategoryCreateRequest("CLUB2", "Club", ItemKind.Music)); // un « Club » a la racine, en plus de « Gold › Club »
        await lib.Browser.RefreshTreeAsync();
        Show(post, lib, "Gold");
        long id = lib.Browser.Items.First(r => !r.IsMissing).Id;
        await lib.OpenSheetAsync(id);
        Settle(post);
        var sheet = lib.Sheet!;

        sheet.NewSecondaryText = "club";
        post.Tick(2);
        sheet.CategorySuggestions.Should().HaveCount(2);
        sheet.CategorySuggestions.Select(s => s.ParentText).Should().BeEquivalentTo(new[] { "", "dans Gold" }, "le parent distingue les deux « Club »");
        var root = sheet.CategorySuggestions.Single(s => !s.HasParent);
        var button = post.Find<ItemsControl>("SuggestionList")!.GetVisualDescendants().OfType<Button>().Single(b => ReferenceEquals(b.DataContext, root));
        button.Focusable.Should().BeFalse("la frappe reste au champ");
        button.Command!.Execute(button.CommandParameter);
        Settle(post);

        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(root.Category.Id);
        sheet.SecondaryTags.Single().Path.Should().Be("Club");
        sheet.NewSecondaryText.Should().BeEmpty();
        sheet.NewSecondaryText = "club";
        sheet.CategorySuggestions.Single().ParentText.Should().Be("dans Gold", "une etiquette deja posee n'est plus proposee");
    }

    [AvaloniaFact]
    public async Task A_jingle_is_offered_only_jingle_categories()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        Show(post, lib, "Impacts");
        long id = lib.Browser.Items.First().Id;
        await lib.OpenSheetAsync(id);
        Settle(post);
        var sheet = lib.Sheet!;
        sheet.IsSecondaryFieldFocused = true;
        sheet.CategorySuggestions.Select(s => s.Category.Kind).Should().OnlyContain(k => k == ItemKind.Jingle || k == ItemKind.Id || k == ItemKind.Sweeper);
        sheet.CategorySuggestions.Select(s => s.Name).Should().Contain("Foule").And.NotContain("Nouveautés").And.NotContain("Impacts");
        sheet.CategorySuggestions.Single(s => s.Name == "Foule").ParentText.Should().Be("dans Bruitages › Ambiances");
    }

    [AvaloniaFact]
    public async Task Facing_an_older_server_the_tags_are_read_only_and_say_why()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, sheet, _) = OpenGoldSheet(post, 1);
        Demo(post).KnowsSecondaryCategories = false; // (la demonstration garde ses categories : seul le geste est refuse)
        await sheet.LoadAsync();
        Settle(post);

        sheet.CanEditSecondary.Should().BeFalse();
        sheet.SecondaryReadOnlyReason.Should().Be(MediaBrowserViewModel.SecondaryTooOld);
        post.Find<TextBlock>("SecondaryReadOnlyReason")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<TextBox>("SecondaryAddBox")!.IsEffectivelyVisible.Should().BeFalse();
        RemoveButtons(post).Should().OnlyContain(b => !b.IsEffectivelyVisible);
        sheet.RemoveSecondaryCommand.CanExecute(sheet.SecondaryTags.FirstOrDefault()).Should().BeFalse();
        sheet.AddSecondaryCommand.CanExecute(null).Should().BeFalse();
        sheet.IsSecondaryFieldFocused = true;
        sheet.IsSuggesting.Should().BeFalse();
        post.Shot("fiche-etiquettes-serveur-ancien-1600x900", ShotsDir);
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_classify_the_tags_are_read_only_and_say_why()
    {
        await using var post = new DemoPost(1600, 900, role: UserRole.Observer);
        var lib = Open(post);
        Show(post, lib, "Gold");
        await lib.OpenSheetAsync(lib.Browser.Items.First(r => !r.IsMissing).Id);
        Settle(post);
        var sheet = lib.Sheet!;
        sheet.CanEditSecondary.Should().BeFalse();
        sheet.SecondaryReadOnlyReason.Should().Be(MediaDetailViewModel.SecondaryNoRight);
        sheet.ShowNoSecondary.Should().BeTrue("« Aucune » plutot qu'un vide");
        post.Find<TextBox>("SecondaryAddBox")!.IsEffectivelyVisible.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task A_sheet_out_of_rotation_keeps_its_tags_read_only_until_it_is_back()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, sheet, id) = OpenGoldSheet(post, 1);
        await Demo(post).DisableAsync(id);
        await sheet.LoadAsync();
        Settle(post);
        sheet.SecondaryReadOnlyReason.Should().Be(MediaDetailViewModel.SecondaryDisabled);
        await sheet.RestoreItemCommand.ExecuteAsync(null);
        Settle(post);
        sheet.CanEditSecondary.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task A_refusal_from_the_server_is_written_and_the_tags_show_the_server_state()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, id) = OpenGoldSheet(post);
        sheet.NewSecondaryText = "nouv";
        var nouveautes = sheet.SelectedSuggestion!;
        // Un autre poste deplace le titre dans Nouveautés entre-temps : l'ajout est refuse (deja la principale).
        await demo.MoveAsync(new MediaMoveRequest(new[] { id }, CategoryId: 1, Confirmed: true));
        await sheet.AddSecondaryCommand.ExecuteAsync(nouveautes);
        Settle(post);
        sheet.HasError.Should().BeTrue();
        sheet.Status.Should().Contain(MediaCategoryRules.RefusedAlreadyPrimary);
        sheet.SecondaryTags.Should().BeEmpty();
        sheet.NewSecondaryText.Should().Be("nouv", "la frappe reste quand rien n'a ete ajoute");
    }

    [AvaloniaFact]
    public async Task A_title_deleted_elsewhere_gets_no_tag_and_the_sheet_says_so()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, id) = OpenGoldSheet(post);
        sheet.NewSecondaryText = "nouv";
        var nouveautes = sheet.SelectedSuggestion!;
        await demo.DeleteAsync(new MediaDeleteRequest(new[] { id }, Confirmed: true)); // un autre poste
        await sheet.AddSecondaryCommand.ExecuteAsync(nouveautes);
        sheet.HasError.Should().BeTrue();
        sheet.Status.Should().Contain("introuvable");
        sheet.SecondaryTags.Should().BeEmpty("le serveur n'a rien ajouté");
    }

    [AvaloniaFact]
    public async Task Without_an_answer_the_sheet_says_maybe_rereads_and_never_says_refused()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var lib = Open(post);
        Show(post, lib, "Gold");
        long id = lib.Browser.Items.First(r => !r.IsMissing).Id;
        var lost = new LostAnswerStore(demo) { Apply = true };
        var sheet = new MediaDetailViewModel(lost, id, canEdit: true);
        await sheet.LoadAsync();
        sheet.NewSecondaryText = "nouv";
        await sheet.AddSecondaryCommand.ExecuteAsync(null);

        sheet.Status.Should().Contain("n'a pas répondu à temps").And.Contain("la fiche relue le confirme").And.NotContain("impossible");
        sheet.HasError.Should().BeFalse();
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Nouveautés");

        lost.Apply = false;
        await sheet.RemoveSecondaryCommand.ExecuteAsync(sheet.SecondaryTags[0]);
        sheet.Status.Should().Contain("n'a pas répondu à temps").And.Contain("toujours dans « Nouveautés »").And.NotContain("impossible");
        sheet.HasError.Should().BeTrue("rien n'a change : a recommencer");
        sheet.SecondaryTags.Should().ContainSingle();
    }

    [AvaloniaFact]
    public async Task Saving_the_sheet_never_sends_or_drops_the_tags()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        var (_, sheet, id) = OpenGoldSheet(post, 1);
        sheet.Comment = "Version radio";
        sheet.NewSecondaryText = "réc";
        await sheet.SaveCommand.ExecuteAsync(null);
        (await demo.DetailAsync(id))!.SecondaryCategoryIds.Should().Equal(1);
        sheet.SecondaryTags.Select(t => t.Name).Should().Equal("Nouveautés");
        sheet.IsDirty.Should().BeFalse("la frappe du champ d'ajout n'est pas un champ de la fiche");
    }

    /// <summary>Magasin dont la reponse a un ajout ou un retrait se perd (delai) ; <see cref="Apply"/> : le serveur l'a quand meme fait.</summary>
    internal sealed class LostAnswerStore : IMediaStore
    {
        private readonly DemoMediaStore _inner;
        public LostAnswerStore(DemoMediaStore inner) => _inner = inner;
        public bool Apply { get; set; }

        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => _inner.TreeAsync(ct);
        public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default) => _inner.PageAsync(q, ct);
        public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default) => _inner.DetailAsync(id, ct);
        public Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default) => _inner.HistoryAsync(id, take, ct);
        public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default) => _inner.UpdateAsync(id, r, ct);
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => _inner.CategoriesAsync(ct);
        public bool CanMoveMedia => true;
        public bool HasSecondaryCategories => true;

        public async Task<MediaCategoryMembershipResultDto> SetSecondaryCategoryAsync(MediaCategoryMembershipRequest request, CancellationToken ct = default)
        {
            if (Apply) await _inner.SetSecondaryCategoryAsync(request, ct);
            throw new TaskCanceledException("délai dépassé");
        }
    }
}
