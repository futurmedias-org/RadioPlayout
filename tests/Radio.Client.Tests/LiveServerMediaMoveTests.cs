using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Ranger (contrat 1.19) de bout en bout contre un radio-server lance a part (ignore sans RADIO_LIVE_SERVER, comme <see cref="LiveServerVoiceSlotTests"/>) : le vrai
/// magasin du poste (<see cref="ApiMediaStore"/>, JSON genere) et la Médiathèque (<see cref="MediaBrowserViewModel"/>) deplacent des elements d'une categorie a une
/// autre, en une version de synchronisation, annulent, creent un dossier, y ajoutent, le suppriment. La base d'essai doit avoir au moins deux categories et des
/// elements dans la premiere ; un seul element bouge a la fois sauf le lot, et tout est remis en place.
/// <code>
/// $env:RADIO_LIVE_SERVER = "http://127.0.0.1:18080"; $env:RADIO_LIVE_STATION = "DEV"; $env:RADIO_LIVE_ADMIN = "…"; $env:RADIO_LIVE_ADMIN_PASSWORD = "…"
/// dotnet test tests/Radio.Client.Tests --filter FullyQualifiedName~LiveServerMediaMoveTests
/// </code>
/// </summary>
public sealed class LiveServerMediaMoveTests
{
    private static string Env(string name, string? fallback = null)
        => Environment.GetEnvironmentVariable(name) is { Length: > 0 } v ? v : fallback ?? throw new InvalidOperationException($"{name} manquant");

    [LiveServerFact]
    public async Task The_post_moves_undoes_and_files_items_on_a_real_server()
    {
        using var api = new ApiClient(new Uri(Env("RADIO_LIVE_SERVER")), TimeSpan.FromSeconds(30));
        await api.LoginAsync(Env("RADIO_LIVE_ADMIN"), Env("RADIO_LIVE_ADMIN_PASSWORD"), "essai-poste-ranger");
        string code = Env("RADIO_LIVE_STATION", "DEV");
        var store = new ApiMediaStore(api, code);
        var link = new HttpStationLink(api, code);
        store.CanMoveMedia.Should().BeTrue();
        Version.Parse((await api.VersionAsync()).Contract).Should().BeGreaterThanOrEqualTo(new Version(1, 19));

        var browser = new MediaBrowserViewModel(store, new ManualUiClock(), null, null, canEdit: true);
        await browser.InitializeAsync();
        var from = browser.Nodes.First(n => n.IsCategory && n.Count >= 2);
        var to = browser.Nodes.First(n => n.IsCategory && !ReferenceEquals(n, from) && !n.IsDescendantOf(from) && !from.IsDescendantOf(n));
        browser.SelectedNode = from;
        await browser.SearchAsync();
        var rows = browser.Items.Take(2).ToList();
        rows.Should().HaveCount(2);
        var firstPath = (await store.DetailAsync(rows[0].Id))!.FilePath;
        var fromName = (await store.DetailAsync(rows[0].Id))!.CategoryName;
        long before = (await link.GetSyncAsync()).Versions[SyncDomains.Media];

        // Deplacer : une version, la liste suit, le fichier ne bouge pas.
        (await browser.MoveRowsAsync(rows, MediaBrowserViewModel.TargetOf(to)!)).Should().BeTrue();
        browser.HasError.Should().BeFalse(browser.Status);
        browser.MoveNotice.Should().Contain(to.DisplayLabel).And.Contain("prochaine génération");
        var moved = (await store.DetailAsync(rows[0].Id))!;
        moved.CategoryId.Should().Be(to.Dto.CategoryId);
        moved.FilePath.Should().Be(firstPath);
        browser.Items.Should().NotContain(r => rows.Any(x => x.Id == r.Id));
        (await link.GetSyncAsync()).Versions[SyncDomains.Media].Should().Be(before + 1, "deux elements, une version");

        // Annuler.
        await browser.UndoLastCommand.ExecuteAsync(null);
        (await store.DetailAsync(rows[0].Id))!.CategoryName.Should().Be(fromName);
        browser.Items.Select(r => r.Id).Should().Contain(rows.Select(r => r.Id));
        (await link.GetSyncAsync()).Versions[SyncDomains.Media].Should().Be(before + 2);

        // Un dossier : cree, recoit sans toucher a la categorie, se vide, disparait.
        var folder = await browser.CreateFolderAsync("Essai poste " + Guid.NewGuid().ToString("N")[..6]);
        folder.Should().NotBeNull(browser.Status);
        var node = browser.Nodes.Single(n => n.Dto.FolderId == folder!.Id);
        var fresh = browser.Items.Where(r => rows.Any(x => x.Id == r.Id)).ToList();
        (await browser.MoveRowsAsync(fresh, folder!)).Should().BeTrue();
        browser.Nodes.Single(n => n.Dto.FolderId == folder!.Id).Count.Should().Be(2);
        (await store.DetailAsync(rows[0].Id))!.CategoryName.Should().Be(fromName, "un dossier ne change pas la categorie");
        browser.SelectedNode = browser.Nodes.Single(n => n.Dto.FolderId == folder!.Id);
        await browser.SearchAsync();
        browser.Items.Should().HaveCount(2);
        browser.CurrentFolder.Should().NotBeNull();
        (await store.DeleteFolderAsync(folder!.Id)).Should().BeTrue();
        (await store.TreeAsync()).Nodes.Should().NotContain(n => n.FolderId == folder.Id);
        (await store.DetailAsync(rows[0].Id)).Should().NotBeNull("seule l'appartenance part");
        _ = node;
    }
}
