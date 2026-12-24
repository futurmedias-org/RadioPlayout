using System.Net;
using Avalonia.Headless.XUnit;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// « Nouveau dossier… » cree le dossier dans le dossier selectionne de l'arbre (a la racine des dossiers si aucun dossier
/// n'est selectionne). Le serveur accepte un parent depuis le contrat 1.19 (VirtualFolderCreateRequest.ParentId) ; la demonstration fait pareil.
/// </summary>
public sealed class SubfolderTests
{
    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static MediaNodeViewModel FolderNode(MediaLibraryScreenViewModel lib, string label) => lib.Browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == label);

    private static void Create(DemoPost post, MediaLibraryScreenViewModel lib, string name)
    {
        lib.NewFolderCommand.Execute(null);
        post.Tick(3);
        lib.FolderName = name;
        post.Wait(lib.CreateFolderCommand.ExecuteAsync(null));
        post.Tick(5);
    }

    [AvaloniaFact]
    public async Task New_folder_is_created_inside_the_selected_folder()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var parent = FolderNode(lib, "Sélection semaine");
        lib.Browser.SelectedNode = parent;
        post.Tick(5);

        lib.NewFolderCommand.Execute(null);
        post.Tick(3);
        lib.FolderPromptTitle.Should().Be("Nouveau dossier dans « Sélection semaine »", "la fenetre dit ou le dossier se cree");
        lib.FolderName = "Rock";
        post.Wait(lib.CreateFolderCommand.ExecuteAsync(null));
        post.Tick(5);

        lib.IsFolderPromptOpen.Should().BeFalse();
        var child = FolderNode(lib, "Rock");
        child.Dto.ParentKey.Should().Be(parent.Key, "le dossier est un sous-dossier du dossier selectionne");
        child.Parent!.Key.Should().Be(parent.Key);
        child.PathLabel.Should().Be("Sélection semaine › Rock");
        lib.Browser.VisibleNodes.Should().Contain(child, "le sous-dossier se voit sous son parent");
        lib.Browser.Status.Should().Contain("« Rock »").And.Contain("« Sélection semaine »");
        Demo(post).Folders.Single(f => f.Name == "Rock").Should().Match<VirtualFolderDto>(f => f.ParentId == parent.Dto.FolderId && f.Path == "/Sélection semaine/Rock");
    }

    [AvaloniaFact]
    public async Task Without_a_selected_folder_the_folder_is_created_at_the_root()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        lib.Browser.SelectedNode = lib.Browser.Nodes.First(n => n.IsCategory);
        post.Tick(5);
        lib.NewFolderCommand.Execute(null);
        post.Tick(3);
        lib.FolderPromptTitle.Should().Be("Nouveau dossier");
        lib.FolderName = "À la racine";
        post.Wait(lib.CreateFolderCommand.ExecuteAsync(null));
        post.Tick(5);
        FolderNode(lib, "À la racine").Dto.ParentKey.Should().Be("folders", "aucun dossier choisi : a la racine des dossiers");
    }

    [AvaloniaFact]
    public async Task The_parent_is_the_folder_selected_when_the_prompt_opened()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        lib.Browser.SelectedNode = FolderNode(lib, "Été 2026");
        post.Tick(5);
        lib.NewFolderCommand.Execute(null);
        post.Tick(3);
        lib.Browser.SelectedNode = FolderNode(lib, "Sélection semaine"); // la selection change pendant la saisie
        post.Tick(3);
        lib.FolderName = "Plage";
        post.Wait(lib.CreateFolderCommand.ExecuteAsync(null));
        post.Tick(5);
        FolderNode(lib, "Plage").Parent!.DisplayLabel.Should().Be("Été 2026", "le dossier se cree la ou la fenetre l'a annonce");
    }

    [AvaloniaFact]
    public async Task A_name_is_unique_within_its_parent_only()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        lib.Browser.SelectedNode = FolderNode(lib, "Sélection semaine");
        post.Tick(5);
        Create(post, lib, "Été 2026");
        lib.IsFolderPromptOpen.Should().BeFalse("le meme nom qu'un dossier de la racine est permis dans un sous-dossier");
        lib.Browser.Nodes.Count(n => n.IsFolder && n.DisplayLabel == "Été 2026").Should().Be(2);

        lib.Browser.SelectedNode = FolderNode(lib, "Sélection semaine");
        post.Tick(5);
        Create(post, lib, "été 2026");
        lib.IsFolderPromptOpen.Should().BeTrue("deja pris dans ce dossier : la saisie reste ouverte");
        lib.Browser.Status.Should().Contain("existe déjà");
    }

    [AvaloniaFact]
    public async Task The_demo_refuses_to_delete_a_folder_that_has_subfolders_like_the_server()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var parent = FolderNode(lib, "Sélection semaine");
        lib.Browser.SelectedNode = parent;
        post.Tick(5);
        Create(post, lib, "Rock");
        lib.Browser.SelectedNode = FolderNode(lib, "Sélection semaine");
        post.Tick(5);
        post.AnswerNextDialog(confirm: true);
        post.Wait(lib.Browser.DeleteFolderCommand.ExecuteAsync(null));
        post.Tick(5);
        lib.Browser.HasError.Should().BeTrue();
        lib.Browser.Status.Should().Contain("sous-dossiers");
        lib.Browser.Nodes.Should().Contain(n => n.IsFolder && n.DisplayLabel == "Sélection semaine");
    }

    [Fact]
    public async Task The_api_store_sends_the_parent_to_the_server()
    {
        var server = FakeApiServer.Modern((m, p, b) => m == HttpMethod.Post && p == "/api/stations/RADIO/media/folders"
            ? FakeApiServer.Ok(new VirtualFolderDto(9, 1, 4, "Rock", "/Sélection/Rock")) : null, contract: "1.35");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiMediaStore(api, "RADIO");

        var folder = await store.CreateFolderAsync("Rock", parentId: 4);
        folder.ParentId.Should().Be(4);
        var body = server.Requests.Last(r => r.PathAndQuery == "/api/stations/RADIO/media/folders").Body!;
        body.Should().Contain("\"parentId\":4");

        await store.CreateFolderAsync("A la racine");
        server.Requests.Last(r => r.PathAndQuery == "/api/stations/RADIO/media/folders").Body.Should().Contain("\"parentId\":null");
    }

    [Fact]
    public async Task A_server_refusal_of_the_parent_keeps_its_own_words()
    {
        var server = FakeApiServer.Modern((m, p, b) => m == HttpMethod.Post && p == "/api/stations/RADIO/media/folders"
            ? FakeApiServer.Error(HttpStatusCode.BadRequest, "Dossier n° 4 inconnu pour cette station.") : null, contract: "1.35");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiMediaStore(api, "RADIO");
        (await Assert.ThrowsAsync<ApiException>(() => store.CreateFolderAsync("Rock", parentId: 4))).Message.Should().Contain("Dossier n° 4 inconnu");
    }

    private static DemoMediaStore Demo(DemoPost post) => (DemoMediaStore)post.Session.Media;

    /// <summary>Le serveur ne repond pas a la creation : le poste relit l'arbre et dit ce qui s'est vraiment passe, jamais « non créé » sans le savoir.</summary>
    [AvaloniaTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Without_an_answer_the_tree_is_reread_and_says_what_happened(bool createdAnyway)
    {
        await using var post = new DemoPost(1600, 900);
        Open(post);
        var browser = new MediaBrowserViewModel(new SilentCreateStore(Demo(post), createdAnyway), new ManualUiClock(), null, null, true);
        await browser.InitializeAsync();
        var parent = browser.CurrentFolder ?? new MediaMoveTarget(true, 1, "Sélection semaine");
        var made = await browser.CreateFolderAsync("Tardif", parent);
        browser.HasError.Should().BeFalse("le serveur n'a rien refuse");
        browser.Status.Should().NotContain("non créé");
        if (createdAnyway)
        {
            made.Should().NotBeNull();
            browser.Status.Should().Contain("créé");
            browser.Nodes.Should().Contain(n => n.IsFolder && n.DisplayLabel == "Tardif" && n.Parent!.Dto.FolderId == 1);
        }
        else
        {
            made.Should().BeNull();
            browser.Status.Should().Contain("n'apparaît pas encore").And.Contain("peut-être encore en cours").And.NotContain("n'a pas été créé", "la demande peut encore aboutir au serveur");
        }
    }

    /// <summary>Le magasin de demonstration, mais la creation d'un dossier reste sans reponse (apres l'avoir faite, ou non).</summary>
    private sealed class SilentCreateStore : Radio.Client.Core.IMediaStore
    {
        private readonly DemoMediaStore _inner;
        private readonly bool _create;
        public SilentCreateStore(DemoMediaStore inner, bool create) { _inner = inner; _create = create; }
        public bool CanMoveMedia => true;
        public async Task<VirtualFolderDto> CreateFolderAsync(string name, int? parentId = null, CancellationToken ct = default)
        {
            if (_create) await _inner.CreateFolderAsync(name, parentId, ct);
            throw new HttpRequestException("délai dépassé");
        }
        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => _inner.TreeAsync(ct);
        public Task<MediaPageDto> PageAsync(MediaQueryDto query, CancellationToken ct = default) => _inner.PageAsync(query, ct);
        public Task<MediaDetailDto?> DetailAsync(long mediaItemId, CancellationToken ct = default) => _inner.DetailAsync(mediaItemId, ct);
        public Task<MediaHistoryDto?> HistoryAsync(long mediaItemId, int take = 50, CancellationToken ct = default) => _inner.HistoryAsync(mediaItemId, take, ct);
        public Task<MediaDetailDto> UpdateAsync(long mediaItemId, MediaUpdateRequest request, CancellationToken ct = default) => _inner.UpdateAsync(mediaItemId, request, ct);
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => _inner.CategoriesAsync(ct);
    }
}
