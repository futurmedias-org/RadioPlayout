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
/// deplacer un dossier virtuel (contrat 1.36) en le glissant sur un autre dossier ou sur « Dossiers » (racine), ou par « Déplacer le dossier
/// vers… ». Memes refus que le serveur, dits avant le geste ; face a un serveur plus ancien, le geste est grise et la raison ecrite.
/// </summary>
public sealed class FolderMoveTests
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
    private static MediaNodeViewModel FolderNode(MediaLibraryScreenViewModel lib, string label) => lib.Browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == label);
    private static MediaNodeViewModel Root(MediaLibraryScreenViewModel lib) => lib.Browser.Nodes.Single(n => n.Key == "folders");
    private static int Id(MediaNodeViewModel folder) => folder.Dto.FolderId!.Value;

    /// <summary>« Sélection semaine » › « Rock » › « Années 80 », et « Été 2026 » a la racine.</summary>
    private static void AddSubfolders(DemoPost post, MediaLibraryScreenViewModel lib)
    {
        var demo = Demo(post);
        var rock = demo.CreateFolderAsync("Rock", 1).Result; // la demonstration repond tout de suite
        demo.CreateFolderAsync("Années 80", rock.Id).Wait();
        post.Wait(lib.Browser.RefreshTreeAsync());
        post.Tick(5);
    }

    private static ListBoxItem TreeItem(DemoPost post, MediaNodeViewModel node)
    {
        post.Tick(2);
        var tree = post.Find<ListBox>("Tree")!;
        tree.ScrollIntoView(node);
        post.Tick(3);
        return tree.GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, node));
    }

    /// <summary>Le geste complet recu par le systeme d'entree : entree, survol, depot d'un dossier sur un noeud de l'arbre. Rend la phrase ecrite pendant le survol.</summary>
    private static string DropFolderOn(DemoPost post, MediaNodeViewModel folder, MediaNodeViewModel node)
    {
#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11
        var data = new DataObject();
        data.Set(MediaLibraryScreenView.FolderFormat, Id(folder).ToString(System.Globalization.CultureInfo.InvariantCulture));
        post.Toasts.Items.Clear(); // une notification posee sur le bas de l'arbre intercepterait le depot
        post.Tick(2);
        var item = TreeItem(post, node);
        var p = item.TranslatePoint(new Point(item.Bounds.Width / 2, item.Bounds.Height / 2), post.Window)!.Value;
        post.Window.DragDrop(p, RawDragEventType.DragEnter, data, DragDropEffects.Move, RawInputModifiers.None);
        post.Window.DragDrop(p, RawDragEventType.DragOver, data, DragDropEffects.Move, RawInputModifiers.None);
        post.Tick();
        string hint = post.Shell.Library.DropHint;
        post.Window.DragDrop(p, RawDragEventType.Drop, data, DragDropEffects.Move, RawInputModifiers.None);
#pragma warning restore CS0618
        post.Tick(5);
        post.Wait(Task.Delay(1));
        return hint;
    }

    [AvaloniaFact]
    public async Task A_folder_dropped_on_another_folder_goes_into_it_with_its_subfolders()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        AddSubfolders(post, lib);
        var rock = FolderNode(lib, "Rock");

        lib.PreviewFolderDrop(Id(rock), FolderNode(lib, "Été 2026")).Should().BeTrue();
        lib.DropHint.Should().Contain("« Rock »").And.Contain("« Été 2026 »").And.Contain("sous-dossiers");
        post.Wait(lib.DropFolderOnNodeAsync(Id(rock), FolderNode(lib, "Été 2026")));
        post.Tick(5);

        rock = FolderNode(lib, "Rock");
        rock.Parent!.DisplayLabel.Should().Be("Été 2026");
        FolderNode(lib, "Années 80").PathLabel.Should().Be("Été 2026 › Rock › Années 80", "le sous-dossier suit");
        lib.Browser.HasError.Should().BeFalse();
        lib.Browser.Status.Should().Contain("déplacé").And.Contain("« Été 2026 »");
        Demo(post).Folders.Single(f => f.Name == "Années 80").Path.Should().Be("/Été 2026/Rock/Années 80");
    }

    [AvaloniaFact]
    public async Task The_drag_and_drop_gesture_in_the_tree_moves_the_folder_and_says_what_it_does()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        AddSubfolders(post, lib);
        string hint = DropFolderOn(post, FolderNode(lib, "Rock"), Root(lib));
        hint.Should().Contain("la racine des dossiers");
        FolderNode(lib, "Rock").Parent!.Key.Should().Be("folders", "depose sur « Dossiers » : a la racine");
    }

    [AvaloniaFact]
    public async Task A_folder_does_not_go_into_itself_into_a_subfolder_nor_onto_a_category()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        AddSubfolders(post, lib);
        var selection = FolderNode(lib, "Sélection semaine");
        lib.PreviewFolderDrop(Id(selection), FolderNode(lib, "Années 80")).Should().BeFalse();
        lib.DropHint.Should().Contain("ne peut pas aller dans lui-même");
        lib.PreviewFolderDrop(Id(selection), selection).Should().BeFalse();
        lib.PreviewFolderDrop(Id(selection), lib.Browser.Nodes.First(n => n.IsCategory)).Should().BeFalse();
        lib.DropHint.Should().Contain("sur « Dossiers »");
        lib.PreviewFolderDrop(Id(selection), Root(lib)).Should().BeFalse("deja a la racine");
        lib.DropHint.Should().Contain("déjà");

        post.Wait(lib.DropFolderOnNodeAsync(Id(selection), FolderNode(lib, "Années 80")));
        post.Tick(5);
        lib.Browser.HasError.Should().BeTrue();
        FolderNode(lib, "Sélection semaine").Parent!.Key.Should().Be("folders", "rien n'a bouge");
    }

    [AvaloniaFact]
    public async Task A_name_already_taken_in_the_destination_is_refused_before_the_gesture()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        post.Wait(Demo(post).CreateFolderAsync("Été 2026", 1)); // « Sélection semaine › Été 2026 »
        post.Wait(lib.Browser.RefreshTreeAsync());
        post.Tick(5);
        var inner = lib.Browser.Nodes.Single(n => n.IsFolder && n.DisplayLabel == "Été 2026" && n.Parent!.IsFolder);
        lib.PreviewFolderDrop(Id(inner), Root(lib)).Should().BeFalse();
        lib.DropHint.Should().Contain("existe déjà dans la racine des dossiers");
    }

    [AvaloniaFact]
    public async Task Move_folder_to_opens_the_picker_with_the_root_and_the_other_folders_only()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        AddSubfolders(post, lib);
        lib.Browser.SelectedNode = FolderNode(lib, "Rock");
        post.Tick(5);
        lib.Browser.ShowsFolderMove.Should().BeTrue();
        lib.Browser.HasFolderMoveReason.Should().BeFalse();
        lib.Browser.MoveFolderLabel.Should().Be("Déplacer le dossier « Rock » vers…");
        lib.MoveFolderToCommand.CanExecute(null).Should().BeTrue();
        lib.MoveFolderToCommand.Execute(null);
        post.Tick(5);

        var picker = lib.MovePicker!;
        picker.Title.Should().Be("Déplacer le dossier « Rock » vers…");
        picker.ShowsNewFolder.Should().BeFalse();
        picker.Targets.Select(t => t.Label).Should().Equal("Dossiers (racine)", "Été 2026", "Sélection semaine");
        picker.Targets.Should().NotContain(t => t.Label == "Rock" || t.Label == "Années 80", "ni lui-meme ni ses sous-dossiers");
        picker.Targets.Single(t => t.Label == "Sélection semaine").IsCurrent.Should().BeTrue("son dossier actuel est marque ICI");
        picker.Selected = picker.Targets.Single(t => t.Label == "Sélection semaine");
        picker.CanConfirm.Should().BeFalse();
        picker.Selected = picker.Targets.Single(t => t.Label == "Dossiers (racine)");
        picker.Preview.Should().Contain("la racine des dossiers");
        picker.ConfirmLabel.Should().Be("Déplacer le dossier");
        post.Shot("deplacer-dossier-1600x900", LibraryMoveTests.ShotsDir);
        post.Wait(picker.ConfirmCommand.ExecuteAsync(null));
        post.Tick(5);

        lib.IsMovePickerOpen.Should().BeFalse();
        FolderNode(lib, "Rock").Parent!.Key.Should().Be("folders");
        lib.Browser.SelectedNode!.DisplayLabel.Should().Be("Rock", "le dossier deplace reste choisi");
    }

    [AvaloniaFact]
    public async Task Against_a_server_older_than_1_36_the_gesture_is_greyed_and_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        Demo(post).KnowsFolderMove = false;
        var lib = Open(post);
        lib.Browser.SelectedNode = FolderNode(lib, "Été 2026");
        post.Tick(5);
        lib.Browser.ShowsFolderMove.Should().BeTrue("le geste se montre, grise");
        lib.MoveFolderToCommand.CanExecute(null).Should().BeFalse();
        lib.Browser.HasFolderMoveReason.Should().BeTrue();
        lib.Browser.FolderMoveReason.Should().Contain("trop ancien").And.Contain("1.36");
        lib.PreviewFolderDrop(Id(FolderNode(lib, "Été 2026")), FolderNode(lib, "Sélection semaine")).Should().BeFalse();
        lib.DropHint.Should().Contain("trop ancien");
        Demo(post).Folders.Single(f => f.Name == "Été 2026").ParentId.Should().BeNull();
    }

    [Fact]
    public async Task The_api_store_sends_the_move_only_to_a_1_36_server_and_keeps_its_refusals()
    {
        var server = FakeApiServer.Modern((m, p, b) => m == HttpMethod.Post && p == "/api/stations/RADIO/media/folders/7/move"
            ? FakeApiServer.Ok(new VirtualFolderMoveResultDto(true, new VirtualFolderDto(7, 1, 3, "Rock", "/Été/Rock"))) : null, contract: "1.36");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiMediaStore(api, "RADIO");
        store.CanMoveFolders.Should().BeTrue();
        (await store.MoveFolderAsync(7, 3)).Folder!.Path.Should().Be("/Été/Rock");
        server.Requests.Last().Body.Should().Contain("\"parentId\":3");

        server.Respond = (m, p, b) => p.EndsWith("/move", StringComparison.Ordinal) ? FakeApiServer.Error(HttpStatusCode.Conflict, "opération refusée", "Le dossier « Rock » existe déjà dans « Été ».") : null;
        (await Assert.ThrowsAsync<ApiException>(() => store.MoveFolderAsync(7, 3))).Message.Should().Contain("existe déjà");
        server.Respond = (m, p, b) => null; // route absente : 404 sans corps
        (await Assert.ThrowsAsync<NotSupportedException>(() => store.MoveFolderAsync(7, 3))).Message.Should().Contain("1.36");
    }

    [Fact]
    public async Task An_older_server_is_never_asked()
    {
        var server = FakeApiServer.Modern(contract: "1.35");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiMediaStore(api, "RADIO");
        store.CanMoveMedia.Should().BeTrue();
        store.CanMoveFolders.Should().BeFalse();
        int before = server.Requests.Count;
        (await Assert.ThrowsAsync<NotSupportedException>(() => store.MoveFolderAsync(7, null))).Message.Should().Contain("trop ancien");
        server.Requests.Count.Should().Be(before, "rien n'est envoye a un serveur qui ne connait pas la route");
    }

    /// <summary>Sans reponse, l'arbre relu dit ce qui s'est passe : deplace, ou pas ; jamais en erreur, jamais « non déplacé » sans le savoir.</summary>
    [AvaloniaTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Without_an_answer_the_tree_is_reread_and_says_whether_the_folder_moved(bool movedAnyway)
    {
        await using var post = new DemoPost(1600, 900);
        Open(post);
        var browser = new MediaBrowserViewModel(new FakeFolderStore(Demo(post)) { Silent = true, MoveAnyway = movedAnyway }, new ManualUiClock(), null, null, true);
        await browser.InitializeAsync();
        var ete = browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == "Été 2026");
        (await browser.MoveFolderAsync(ete, browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == "Sélection semaine"))).Should().Be(movedAnyway);
        browser.HasError.Should().BeFalse("le serveur n'a rien refuse");
        browser.Status.Should().NotContain("non déplacé");
        browser.Status.Should().Contain(movedAnyway ? "déplacé dans « Sélection semaine »" : "n'apparaît pas encore");
        if (!movedAnyway) browser.Status.Should().Contain("peut-être encore en cours").And.NotContain("n'a pas été déplacé", "la demande peut encore aboutir au serveur");
        browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == "Été 2026").Parent!.IsFolder.Should().Be(movedAnyway);
    }

    /// <summary>Le serveur demande confirmation (une horloge tire dans un dossier ancetre) : la question est posee, la reponse decide.</summary>
    [AvaloniaTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task When_the_server_asks_the_question_is_put_before_moving(bool confirm)
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var store = new FakeFolderStore(Demo(post)) { Ask = true };
        var browser = new MediaBrowserViewModel(store, new ManualUiClock(), null, null, true) { Dialogs = post.DialogService };
        await browser.InitializeAsync();
        post.AnswerNextDialog(confirm: confirm);
        var moving = browser.MoveFolderAsync(browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == "Été 2026"), browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == "Sélection semaine"));
        post.Wait(moving);
        moving.Result.Should().Be(confirm);
        store.Calls.Should().Equal(confirm ? new[] { false, true } : new[] { false }, "une demande sans confirmation, puis la confirmee seulement sur oui");
        browser.HasError.Should().BeFalse();
        browser.Status.Should().Contain(confirm ? "déplacé" : "laissé à sa place");
        _ = lib;
    }

    [AvaloniaFact]
    public async Task A_confirmed_move_the_server_still_does_not_apply_is_never_said_moved()
    {
        await using var post = new DemoPost(1600, 900);
        Open(post);
        var store = new FakeFolderStore(Demo(post)) { Ask = true, AskAgain = true };
        var browser = new MediaBrowserViewModel(store, new ManualUiClock(), null, null, true) { Dialogs = post.DialogService };
        await browser.InitializeAsync();
        post.AnswerNextDialog(confirm: true);
        var moving = browser.MoveFolderAsync(browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == "Été 2026"), browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == "Sélection semaine"));
        post.Wait(moving);
        moving.Result.Should().BeFalse("le serveur n'a rien ecrit");
        store.Calls.Should().Equal(false, true);
        browser.HasError.Should().BeTrue();
        browser.Status.Should().Contain("non déplacé").And.NotContain("déplacé dans");
    }

    [AvaloniaFact]
    public async Task The_demo_answers_an_unknown_folder_like_the_server()
    {
        await using var post = new DemoPost(1600, 900);
        Open(post);
        (await Assert.ThrowsAsync<KeyNotFoundException>(() => Demo(post).MoveFolderAsync(999, null))).Message.Should().Contain("Dossier n° 999 inconnu");
    }

    /// <summary>Le magasin de demonstration, avec un deplacement de dossier qui reste sans reponse ou qui demande confirmation.</summary>
    private sealed class FakeFolderStore : Radio.Client.Core.IMediaStore
    {
        private readonly DemoMediaStore _inner;
        public FakeFolderStore(DemoMediaStore inner) => _inner = inner;
        public bool Silent { get; init; }
        public bool MoveAnyway { get; init; }
        public bool Ask { get; init; }
        public bool AskAgain { get; init; }
        public List<bool> Calls { get; } = new();
        public bool CanMoveMedia => true;
        public bool CanMoveFolders => true;
        public async Task<VirtualFolderMoveResultDto> MoveFolderAsync(int folderId, int? parentId, bool confirmed = false, CancellationToken ct = default)
        {
            Calls.Add(confirmed);
            if (Silent)
            {
                if (MoveAnyway) await _inner.MoveFolderAsync(folderId, parentId, true, ct);
                throw new ApiException(HttpStatusCode.GatewayTimeout, null, "délai dépassé");
            }
            if (Ask && (!confirmed || AskAgain)) return new VirtualFolderMoveResultDto(false, null, "Déplacer le dossier « Été 2026 » dans « Sélection semaine » ?", "Ce que tire l'horloge MATIN change.");
            return await _inner.MoveFolderAsync(folderId, parentId, true, ct);
        }
        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => _inner.TreeAsync(ct);
        public Task<MediaPageDto> PageAsync(MediaQueryDto query, CancellationToken ct = default) => _inner.PageAsync(query, ct);
        public Task<MediaDetailDto?> DetailAsync(long mediaItemId, CancellationToken ct = default) => _inner.DetailAsync(mediaItemId, ct);
        public Task<MediaHistoryDto?> HistoryAsync(long mediaItemId, int take = 50, CancellationToken ct = default) => _inner.HistoryAsync(mediaItemId, take, ct);
        public Task<MediaDetailDto> UpdateAsync(long mediaItemId, MediaUpdateRequest request, CancellationToken ct = default) => _inner.UpdateAsync(mediaItemId, request, ct);
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => _inner.CategoriesAsync(ct);
    }
}
