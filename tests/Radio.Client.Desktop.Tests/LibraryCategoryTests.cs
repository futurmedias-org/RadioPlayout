using System.Net;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Gerer les categories depuis la Médiathèque (contrat 1.25, complement ADR-0035 du 2026-11-08) : creation (code, nom, nature, couleur), refus du
/// serveur ecrit tel quel, la categorie creee choisie partout ; « Supprimer la catégorie… » grise avec la raison du serveur (elements, sous-categories, horloges),
/// confirmation en rouge, refus arrive entre-temps (409) ecrit tel quel, serveur de moins de 1.25 qui ne propose rien, compte sans le droit de classer. Le mode
/// demonstration sert de magasin en conditions reelles headless ; le magasin de l'API est joue devant un faux serveur HTTP.
/// </summary>
public sealed class LibraryCategoryTests
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_CATEGORIES") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "categories");

    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static DemoMediaStore Demo(DemoPost post) => (DemoMediaStore)post.Session.Media;

    /// <summary>Le noeud d'une categorie (le groupe Types a aussi des « Sweepers », « Info »…).</summary>
    private static MediaNodeViewModel Node(MediaLibraryScreenViewModel lib, string label) => lib.Browser.Nodes.First(n => n.IsCategory && n.DisplayLabel == label);

    private static void Select(DemoPost post, MediaLibraryScreenViewModel lib, string label)
    {
        lib.Browser.SelectedNode = Node(lib, label);
        post.Tick(5);
        post.Wait(Task.Delay(1));
    }

    private static void Press(DemoPost post, Key key, PhysicalKey physical)
    {
        post.Window.KeyPress(key, RawInputModifiers.None, physical, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
    }

    /// <summary>Le clic droit sur l'arbre : le menu s'ouvre, ses elements se lient a l'ecran ; rend les elements nommes.</summary>
    private static Dictionary<string, MenuItem> OpenTreeMenu(DemoPost post)
    {
        var tree = post.Find<ListBox>("Tree")!;
        var menu = tree.ContextMenu!;
        menu.Open(tree);
        post.Tick(3);
        return menu.Items.OfType<MenuItem>().Where(m => !string.IsNullOrEmpty(m.Name)).ToDictionary(m => m.Name!);
    }

    /// <summary>Clic droit recu par le systeme d'entree sur la ligne d'un noeud de l'arbre.</summary>
    private static void RightClick(DemoPost post, MediaNodeViewModel node)
    {
        var tree = post.Find<ListBox>("Tree")!;
        tree.ScrollIntoView(node);
        post.Tick(3);
        var item = tree.GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, node));
        var at = item.TranslatePoint(new Point(item.Bounds.Width / 2, item.Bounds.Height / 2), post.Window)!.Value;
        post.Window.MouseDown(at, MouseButton.Right);
        post.Window.MouseUp(at, MouseButton.Right);
        post.Tick(5);
    }

    private static void CloseTreeMenu(DemoPost post)
    {
        post.Find<ListBox>("Tree")!.ContextMenu!.Close();
        post.Tick(2);
    }

    // ------------------------------------------------------------------ creer

    [AvaloniaFact]
    public async Task A_new_category_is_typed_in_a_window_the_server_refusal_is_written_as_is_and_the_category_lands_selected_everywhere()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        lib.CanManageCategories.Should().BeTrue("la demonstration a le droit de classer");
        var menu = OpenTreeMenu(post);
        menu["TreeNewCategory"].IsVisible.Should().BeTrue();
        menu["TreeNewCategory"].IsEffectivelyEnabled.Should().BeTrue();
        CloseTreeMenu(post);
        post.Shell.Palette.All.Should().Contain(c => c.Title == "Médiathèque : nouvelle catégorie…");

        lib.NewCategoryCommand.Execute(null);
        post.Tick(5);
        lib.IsCategoryPromptOpen.Should().BeTrue();
        post.Find<TextBox>("CategoryCodeBox")!.IsFocused.Should().BeTrue("la frappe va au code");
        lib.CategoryKind.Should().Be(ItemKind.Music, "rien de choisi dans l'arbre : musique");
        lib.CreateCategoryCommand.CanExecute(null).Should().BeFalse("un code d'abord");

        // Code deja pris (casse ignoree) : la phrase du serveur, la saisie reste ouverte pour corriger.
        lib.CategoryCode = "gold";
        post.Tick();
        Press(post, Key.Enter, PhysicalKey.Enter);
        lib.IsCategoryPromptOpen.Should().BeTrue();
        lib.CategoryPromptError.Should().Be("Catégorie non créée : La catégorie gold existe déjà pour cette station.");
        post.Find<TextBlock>("CategoryPromptErrorText")!.IsEffectivelyVisible.Should().BeTrue();

        // Couleur mal ecrite : refusee de meme, rien n'est cree.
        int before = (await demo.CategoriesAsync()).Count;
        lib.CategoryCode = "VOIX-OFF";
        lib.CategoryColor = "bleu";
        lib.HasCategoryColorPreview.Should().BeFalse();
        Press(post, Key.Enter, PhysicalKey.Enter);
        lib.CategoryPromptError.Should().Contain("Couleur : format #RRGGBB attendu");
        (await demo.CategoriesAsync()).Should().HaveCount(before);

        // La palette remplit le champ ; la meme pastille une seconde fois le vide.
        lib.PickCategoryColorCommand.Execute("#10B981");
        lib.CategoryColor.Should().Be("#10B981");
        lib.HasCategoryColorPreview.Should().BeTrue();
        lib.PickCategoryColorCommand.Execute("#10B981");
        lib.CategoryColor.Should().BeEmpty();
        lib.PickCategoryColorCommand.Execute("#10B981");
        lib.CategoryName = "Voix off";
        lib.CategoryKind = ItemKind.Voicetrack;
        post.Tick(3);
        post.Shot("nouvelle-categorie-1600x900", ShotsDir);

        Press(post, Key.Enter, PhysicalKey.Enter);
        lib.IsCategoryPromptOpen.Should().BeFalse();
        var created = (await demo.CategoriesAsync()).Single(c => c.Code == "VOIX-OFF");
        created.Name.Should().Be("Voix off");
        created.Kind.Should().Be(ItemKind.Voicetrack);
        created.Color.Should().Be("#10B981");
        created.ParentId.Should().BeNull("a la racine");

        // Choisie dans l'arbre (vide : elle se montre quand meme), proposee par la bande AJOUTS et par « Déplacer vers… », et supprimable aussitot.
        var node = lib.Browser.SelectedNode!;
        node.Dto.CategoryId.Should().Be(created.Id);
        node.DisplayLabel.Should().Be("Voix off");
        lib.Browser.VisibleNodes.Should().Contain(node);
        lib.Browser.Imports.Categories.Should().Contain(c => c.Id == created.Id);
        lib.Browser.Status.Should().StartWith("Catégorie « Voix off » créée (Voice track)");
        lib.Browser.HasError.Should().BeFalse();
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeTrue("vide et inutilisee : elle peut repartir");
        post.Tick(5);
        post.Find<ListBox>("Tree")!.IsKeyboardFocusWithin.Should().BeTrue("le clavier revient a l'arbre, sur la categorie creee");
        post.Shot("categorie-creee-1600x900", ShotsDir);

        Select(post, lib, "Gold");
        lib.Browser.SelectedItem = lib.Browser.Items[0];
        lib.Browser.MoveToCommand.Execute(null);
        post.Tick(5);
        lib.MovePicker!.Targets.Should().Contain(t => !t.IsFolder && t.Target.Id == created.Id);
        lib.MovePicker.CancelCommand.Execute(null);
        post.Tick(2);

        // Échap ferme sans rien creer ; la nature proposee suit la categorie choisie.
        Select(post, lib, "Sweepers");
        lib.NewCategoryCommand.Execute(null);
        post.Tick(5);
        lib.CategoryKind.Should().Be(ItemKind.Sweeper);
        lib.CategoryCode = "A-JETER";
        Press(post, Key.Escape, PhysicalKey.Escape);
        lib.IsCategoryPromptOpen.Should().BeFalse();
        (await demo.CategoriesAsync()).Should().NotContain(c => c.Code == "A-JETER");
    }

    // ------------------------------------------------------------------ supprimer

    [AvaloniaFact]
    public async Task Delete_is_greyed_with_the_server_reason_written_while_something_is_inside_and_an_empty_category_goes_after_a_red_confirmation()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);

        // Le clic droit sur une categorie de l'arbre la choisit : le menu parle d'elle, pas de la precedente.
        lib.Browser.SelectedNode!.Key.Should().Be("all");
        RightClick(post, Node(lib, "Gold"));
        lib.Browser.SelectedNode!.DisplayLabel.Should().Be("Gold");
        post.Find<ListBox>("Tree")!.ContextMenu!.IsOpen.Should().BeTrue();
        CloseTreeMenu(post);
        post.Wait(Task.Delay(1));

        // Gold : des elements, et une sous-categorie (Club). Grise, les raisons du serveur ecrites sous le geste et en infobulle.
        var server = (await demo.CategoriesAsync()).Single(c => c.Code == "GOLD").DeleteBlockers!;
        server.Should().HaveCount(2);
        lib.Browser.ShowsCategoryDelete.Should().BeTrue();
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeFalse();
        lib.Browser.DeleteCategoryBlockers.Should().Equal(server);
        server[0].Should().StartWith("La catégorie GOLD porte encore ").And.EndWith(" élément(s) : déplacez-les ou supprimez-les d'abord.");
        server[1].Should().Be("La catégorie GOLD a des sous-catégories : supprimez-les d'abord.");
        var menu = OpenTreeMenu(post);
        var delete = menu["TreeDeleteCategory"];
        delete.IsVisible.Should().BeTrue();
        delete.IsEffectivelyEnabled.Should().BeFalse("des elements sont ranges dedans");
        delete.Header.Should().Be("Supprimer la catégorie « Gold »…");
        ToolTip.GetTip(delete).Should().Be(lib.Browser.DeleteCategoryHint);
        ToolTip.GetShowOnDisabled(delete).Should().BeTrue("l'infobulle d'un geste grise se lit");
        lib.Browser.DeleteCategoryHint.Should().Contain(server[0]).And.Contain(server[1]);
        var reason = menu["TreeDeleteCategoryReason"];
        reason.IsVisible.Should().BeTrue("la raison est aussi ecrite, sans survol");
        ((TextBlock)reason.Header!).Text.Should().Contain("porte encore").And.Contain("sous-catégories");
        CloseTreeMenu(post);

        // Une categorie vide que rien n'utilise : le geste est la, rien n'est ecrit dessous.
        Select(post, lib, "Émissions spéciales");
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeTrue();
        lib.Browser.HasDeleteCategoryReason.Should().BeFalse();
        menu = OpenTreeMenu(post);
        menu["TreeDeleteCategory"].IsEffectivelyEnabled.Should().BeTrue();
        menu["TreeDeleteCategoryReason"].IsVisible.Should().BeFalse();
        CloseTreeMenu(post);

        // « Garder la catégorie » : rien ne part.
        var run = lib.Browser.DeleteCategoryCommand.ExecuteAsync(null);
        post.Tick(3);
        var d = post.Dialogs.Current!;
        d.Question.Should().Be("Supprimer la catégorie « Émissions spéciales » ?");
        d.Verb.Should().Be("Supprimer la catégorie");
        d.IsDestructive.Should().BeTrue("definitif : verbe en rouge, focus sur le choix sur");
        d.SafeChoice.Should().Be("Garder la catégorie");
        d.Detail.Should().Contain("aucun élément").And.Contain("définitif");
        post.Shot("supprimer-categorie-1600x900", ShotsDir);
        d.CancelCommand.Execute(null);
        post.Wait(run);
        post.Tick(3);
        demo.CategoryDeleteCalls.Should().Be(0);
        lib.Browser.Nodes.Should().Contain(n => n.DisplayLabel == "Émissions spéciales");

        post.AnswerNextDialog(confirm: true);
        post.Wait(lib.Browser.DeleteCategoryCommand.ExecuteAsync(null));
        post.Tick(5);
        demo.CategoryDeleteCalls.Should().Be(1);
        (await demo.CategoriesAsync()).Should().NotContain(c => c.Code == "EMISSIONS");
        lib.Browser.Nodes.Should().NotContain(n => n.DisplayLabel == "Émissions spéciales", "l'arbre se relit");
        lib.Browser.Imports.Categories.Should().NotContain(c => c.Code == "EMISSIONS", "la bande AJOUTS aussi");
        lib.Browser.SelectedNode!.Key.Should().Be("all");
        lib.Browser.Status.Should().Be("Catégorie « Émissions spéciales » supprimée");
        lib.Browser.HasError.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Delete_follows_the_tree_when_this_post_fills_or_empties_a_category()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        Select(post, lib, "Gold");
        var row = lib.Browser.Items.First(r => !r.IsMissing);

        post.Wait(lib.DropOnNodeAsync(new[] { row }, Node(lib, "Émissions spéciales")));
        post.Tick(5);
        Select(post, lib, "Émissions spéciales");
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeFalse("un element vient d'y etre range");
        lib.Browser.DeleteCategoryReason.Should().Be("La catégorie EMISSIONS porte encore 1 élément(s) : déplacez-les ou supprimez-les d'abord.");

        post.Wait(lib.Browser.UndoLastCommand.ExecuteAsync(null));
        post.Tick(5);
        Select(post, lib, "Émissions spéciales");
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeTrue("Ctrl+Z l'a videe : elle peut partir");
    }

    [AvaloniaFact]
    public async Task A_refusal_arriving_after_the_list_was_read_is_written_as_the_server_says_it_and_greys_the_gesture()
    {
        await using var post = new DemoPost(1280, 720);
        var lib = Open(post);
        var demo = Demo(post);
        Select(post, lib, "Émissions spéciales");
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeTrue();

        // Entre la lecture et le geste, une horloge s'est mise a tirer dedans (autre poste, administration) : le serveur refuse.
        const string Clock = "La catégorie EMISSIONS sert dans les horloges MATIN : changez ces créneaux d'abord.";
        demo.CategoryRefusals[14] = Clock;
        post.AnswerNextDialog(confirm: true);
        var run = lib.Browser.DeleteCategoryCommand.ExecuteAsync(null);
        post.Tick(5);
        // La reponse a la confirmation : la phrase du serveur en entier, dans la fenetre.
        var info = post.Dialogs.Current!;
        info.IsInfo.Should().BeTrue();
        info.Question.Should().Be("Catégorie « Émissions spéciales » non supprimée");
        info.Detail.Should().Be(Clock);
        post.Shot("supprimer-categorie-refus-dialogue-1280x720", ShotsDir);
        info.ConfirmCommand.Execute(null);
        post.Wait(run);
        post.Tick(5);
        lib.Browser.Status.Should().Be("Catégorie « Émissions spéciales » non supprimée : " + Clock);
        lib.Browser.HasError.Should().BeTrue();
        lib.Browser.Nodes.Should().Contain(n => n.DisplayLabel == "Émissions spéciales");
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeFalse("la liste relue dit maintenant pourquoi");
        lib.Browser.DeleteCategoryReason.Should().Be(Clock);
        // Un refus n'est pas une panne : la liste ne dit pas « La médiathèque ne répond pas », la phrase reste dans la barre d'etat (abregee, entiere en infobulle).
        lib.Browser.LoadFailed.Should().BeFalse();
        post.Find<Control>("ErrorState")!.IsEffectivelyVisible.Should().BeFalse();
        lib.ShowEmpty.Should().BeTrue("la categorie est vide, la liste le dit");
        var status = post.Find<TextBlock>("BrowserStatus")!;
        status.IsEffectivelyVisible.Should().BeTrue();
        ToolTip.GetTip(status).Should().Be(lib.Browser.Status);
        post.Shot("supprimer-categorie-refus-1280x720", ShotsDir);
    }

    [AvaloniaFact]
    public async Task A_server_older_than_1_25_offers_no_delete_and_says_it_is_too_old()
    {
        await using var post = new DemoPost(1600, 900);
        Demo(post).DeletesCategories = false; // comme un serveur 1.24 : pas de DeleteBlockers
        var lib = Open(post);
        Select(post, lib, "Émissions spéciales");
        lib.Browser.DeleteCategoryBlockers.Should().BeNull();
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeFalse("ce serveur ne sait pas supprimer une categorie");
        lib.Browser.DeleteCategoryReason.Should().Be(MediaBrowserViewModel.CategoryDeleteTooOldHint);
        MediaBrowserViewModel.CategoryDeleteTooOldHint.Should().Contain("trop ancien").And.Contain("1.25").And.Contain("mettez-le à jour");
        var menu = OpenTreeMenu(post);
        menu["TreeDeleteCategory"].IsEffectivelyEnabled.Should().BeFalse();
        ((TextBlock)menu["TreeDeleteCategoryReason"].Header!).Text.Should().Be(MediaBrowserViewModel.CategoryDeleteTooOldHint);
        CloseTreeMenu(post);
        lib.NewCategoryCommand.CanExecute(null).Should().BeTrue("creer existe depuis le contrat 1.14");
        Demo(post).CategoryDeleteCalls.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_classify_nothing_is_offered()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Host);
        var lib = Open(post);
        Select(post, lib, "Émissions spéciales");
        lib.CanManageCategories.Should().BeFalse();
        lib.NewCategoryCommand.CanExecute(null).Should().BeFalse();
        lib.Browser.ShowsCategoryDelete.Should().BeFalse();
        lib.Browser.DeleteCategoryCommand.CanExecute(null).Should().BeFalse();
        var menu = OpenTreeMenu(post);
        menu["TreeNewCategory"].IsVisible.Should().BeFalse("visible seulement avec le droit de classer");
        menu["TreeDeleteCategory"].IsVisible.Should().BeFalse();
        menu["TreeDeleteCategoryReason"].IsVisible.Should().BeFalse();
        CloseTreeMenu(post);
        post.Shell.Palette.All.Should().NotContain(c => c.Title == "Médiathèque : nouvelle catégorie…");
    }

    // ------------------------------------------------------------------ le magasin de l'API devant un faux serveur

    private const string Station = "/api/stations/RADIO";

    /// <summary>
    /// Un serveur de ce contrat : une station, ses categories (<paramref name="categories"/>, rendues telles quelles), un arbre qui en montre les codes et noms
    /// (<paramref name="tree"/>, la categorie vide « Vide », n° 5, par defaut) et ce que <paramref name="more"/> ajoute.
    /// </summary>
    private static FakeApiServer Server(string contract, object categories, Func<HttpMethod, string, string?, HttpResponseMessage?>? more = null, List<(int Id, string Label)>? tree = null)
    {
        tree ??= new List<(int, string)> { (5, "VIDE · Vide") };
        return FakeApiServer.Modern((m, p, b) =>
        {
            if (more?.Invoke(m, p, b) is { } answer) return answer;
            if (m == HttpMethod.Get && p == Station + "/media/tree")
                return FakeApiServer.Ok(new MediaTreeDto(1, 0, new List<MediaTreeNodeDto> { new("all", null, "Tout", 0, Filter: "live"), new("categories", null, "Catégories", 0) }
                    .Concat(tree.Select(c => new MediaTreeNodeDto("cat:" + c.Id, "categories", c.Label, 0, CategoryId: c.Id))).ToList()));
            if (m == HttpMethod.Get && p == Station + "/categories") return FakeApiServer.Ok(categories);
            if (m == HttpMethod.Get && p.StartsWith(Station + "/media/page?", StringComparison.Ordinal)) return FakeApiServer.Ok(new MediaPageDto(0, 0, new List<MediaItemDto>()));
            return null;
        }, contract);
    }

    private static async Task<(ApiMediaStore Store, MediaBrowserViewModel Browser, ApiClient Api)> Connect(FakeApiServer server)
    {
        var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiMediaStore(api, "RADIO");
        var browser = new MediaBrowserViewModel(store, new ManualUiClock(), null, null, true) { CanClassify = true };
        await browser.InitializeAsync();
        browser.SelectedNode = browser.Nodes.Single(n => n.Dto.CategoryId == 5);
        await Settle(browser);
        return (store, browser, api);
    }

    /// <summary>La recherche lancee par le choix d'un noeud est finie : elle n'effacera pas la phrase d'un geste qui suit.</summary>
    private static async Task Settle(MediaBrowserViewModel browser)
    {
        for (int i = 0; i < 200 && browser.IsBusy; i++) await Task.Delay(10);
        browser.IsBusy.Should().BeFalse();
    }

    [Fact]
    public async Task Through_the_api_a_409_after_the_list_was_read_is_written_with_the_server_detail()
    {
        const string Detail = "La catégorie VIDE porte encore 3 élément(s) : déplacez-les ou supprimez-les d'abord.";
        var server = Server("1.25", new[] { new CategoryDto(5, 1, "VIDE", "Vide", ItemKind.Music, null, null, Array.Empty<string>()) },
            (m, p, _) => m == HttpMethod.Delete && p == Station + "/categories/5" ? FakeApiServer.Error(HttpStatusCode.Conflict, "opération refusée", Detail) : null);
        var (store, browser, api) = await Connect(server);
        using var _ = api;
        store.CanManageCategories.Should().BeTrue();
        browser.SelectedCategory!.DeleteBlockers.Should().BeEmpty("le serveur 1.25 dit qu'elle peut partir");
        browser.DeleteCategoryCommand.CanExecute(null).Should().BeTrue();

        await browser.DeleteCategoryCommand.ExecuteAsync(null);
        server.Requests.Should().ContainSingle(r => r.Method == HttpMethod.Delete && r.PathAndQuery == Station + "/categories/5");
        browser.Status.Should().Be("Catégorie « Vide » non supprimée : " + Detail, "le detail du serveur, tel quel");
        browser.HasError.Should().BeTrue();
        browser.Nodes.Should().Contain(n => n.Dto.CategoryId == 5);
        (await Assert.ThrowsAsync<ApiException>(() => store.DeleteCategoryAsync(5))).Status.Should().Be(HttpStatusCode.Conflict);
    }

    [Fact]
    public async Task Through_the_api_a_deleted_category_comes_back_as_the_server_returns_it()
    {
        var category = new CategoryDto(5, 1, "VIDE", "Vide", ItemKind.Music, null, null, Array.Empty<string>());
        var server = Server("1.25", new[] { category },
            (m, p, _) => m == HttpMethod.Delete && p == Station + "/categories/5" ? FakeApiServer.Ok(category) : null);
        var (store, _, api) = await Connect(server);
        using var __ = api;
        (await store.DeleteCategoryAsync(5)).Code.Should().Be("VIDE", "200 avec la categorie supprimee (contrat 1.25)");
    }

    [Fact]
    public async Task A_server_older_than_1_25_is_never_asked_to_delete_and_the_post_says_why()
    {
        // Un serveur 1.24 ne connait pas DeleteBlockers : le champ est absent du JSON.
        var server = Server("1.24", new[] { new { id = 5, stationId = 1, code = "VIDE", name = "Vide", kind = 0, color = (string?)null, parentId = (int?)null } });
        var (store, browser, api) = await Connect(server);
        using var _ = api;
        browser.SelectedCategory!.DeleteBlockers.Should().BeNull();
        browser.ShowsCategoryDelete.Should().BeTrue("le geste se voit, grise, avec la raison");
        browser.DeleteCategoryCommand.CanExecute(null).Should().BeFalse();
        browser.DeleteCategoryReason.Should().Be(MediaBrowserViewModel.CategoryDeleteTooOldHint);
        var refused = await Assert.ThrowsAsync<NotSupportedException>(() => store.DeleteCategoryAsync(5));
        refused.Message.Should().Be(ApiMediaStore.CategoryDeleteTooOld);
        server.Requests.Should().NotContain(r => r.Method == HttpMethod.Delete, "jamais de route inconnue d'un serveur ancien");
    }

    [Fact]
    public async Task Through_the_api_creation_posts_the_form_and_a_refusal_is_the_server_sentence()
    {
        var categories = new List<CategoryDto> { new(5, 1, "VIDE", "Vide", ItemKind.Music, null, null, Array.Empty<string>()) };
        var tree = new List<(int Id, string Label)> { (5, "VIDE · Vide") };
        var server = Server("1.25", categories, (m, p, b) =>
        {
            if (m != HttpMethod.Post || p != Station + "/categories") return null;
            if (b!.Contains("\"VIDE\"")) return FakeApiServer.Error(HttpStatusCode.Conflict, "opération refusée", "La catégorie VIDE existe déjà pour cette station.");
            if (b.Contains("\"bleu\"")) return FakeApiServer.Error(HttpStatusCode.BadRequest, "requête invalide", "Couleur : format #RRGGBB attendu (ex. #6C9CFF).");
            var created = new CategoryDto(6, 1, "JINGLES", "Jingles", ItemKind.Jingle, "#F59E0B", null);
            categories.Add(created with { DeleteBlockers = Array.Empty<string>() });
            tree.Add((6, "JINGLES · Jingles"));
            return FakeApiServer.Ok(created);
        }, tree);
        var (_, browser, api) = await Connect(server);
        using var __ = api;

        (await browser.CreateCategoryAsync(new CategoryCreateRequest("VIDE", "Autre"))).Refusal.Should().Be("La catégorie VIDE existe déjà pour cette station.");
        (await browser.CreateCategoryAsync(new CategoryCreateRequest("JINGLES", Color: "bleu"))).Refusal.Should().Be("Couleur : format #RRGGBB attendu (ex. #6C9CFF).");
        var (created, refusal) = await browser.CreateCategoryAsync(new CategoryCreateRequest("JINGLES", "Jingles", ItemKind.Jingle, "#F59E0B"));
        refusal.Should().BeNull();
        created!.Id.Should().Be(6);
        var post = server.Requests.Last(r => r.Method == HttpMethod.Post && r.PathAndQuery == Station + "/categories");
        post.Body.Should().Contain("\"code\":\"JINGLES\"").And.Contain("\"name\":\"Jingles\"").And.Contain("\"kind\":1").And.Contain("\"color\":\"#F59E0B\"");
        browser.SelectedCategory!.Id.Should().Be(6, "les categories se relisent et la nouvelle est choisie");
    }

    [Fact]
    public async Task A_server_older_than_1_14_cannot_create_and_the_post_says_why()
    {
        var server = Server("1.13", Array.Empty<CategoryDto>()); // POST S/categories inconnu : 404 sans corps
        var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        using var _ = api;
        await api.LoginAsync("julie", "secret");
        var store = new ApiMediaStore(api, "RADIO");
        (await Assert.ThrowsAsync<NotSupportedException>(() => store.CreateCategoryAsync(new CategoryCreateRequest("X")))).Message.Should().Be(ApiMediaStore.CategoryCreateTooOld);
    }
}
