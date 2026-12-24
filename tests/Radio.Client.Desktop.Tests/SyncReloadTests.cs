using System.IO;
using Avalonia.Headless.XUnit;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Synchronisation des postes (contrat 1.14) cote ecrans : un message « sync » relaye par <see cref="StationSync"/> recharge en silence ce qui a
/// deja ete lu, en gardant la selection, le noeud courant, la recherche et les filtres ; un ecran ferme se recharge a sa prochaine ouverture sans
/// requete avant ; un editeur qui garde des modifications n'est jamais ecrase : le bandeau « Modifié ailleurs · Recharger » le dit, et il se
/// relit des qu'il redevient propre.
/// </summary>
public sealed class SyncReloadTests
{
    /// <summary>Mediatheque modifiable « ailleurs » (comme le serveur) : categories et elements, arbre et pages calcules a chaque appel.</summary>
    private sealed class SyncMediaStore : IMediaStore
    {
        public List<CategoryDto> Categories { get; } = new();
        public List<MediaItemDto> Items { get; } = new();
        public int TreeCalls { get; private set; }
        public int PageCalls { get; private set; }

        public static MediaItemDto Item(long id, string artist, string title, int category)
            => new(id, 1, ItemKind.Music, category, title, artist, null, 2020, 180_000, new CuePointsDto(0, 180_000, null, null, 175_000, null, null, 0), -14,
                $"/srv/audio/{id}.mp3", false, DateTime.UtcNow.AddDays(-30), null, 3, null, null);

        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default)
        {
            TreeCalls++;
            var nodes = new List<MediaTreeNodeDto> { new("all", null, "Tout", Items.Count, Filter: "live"), new("categories", null, "Catégories", Items.Count) };
            foreach (var c in Categories)
                nodes.Add(new MediaTreeNodeDto("cat:" + c.Id, "categories", $"{c.Code} · {c.Name}", Items.Count(i => i.CategoryId == c.Id), CategoryId: c.Id, Kind: c.Kind, Color: c.Color));
            return Task.FromResult(new MediaTreeDto(1, Items.Count, nodes));
        }

        public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default)
        {
            PageCalls++;
            IEnumerable<MediaItemDto> s = Items;
            if (q.CategoryId is { } c) s = s.Where(i => i.CategoryId == c);
            if (!string.IsNullOrWhiteSpace(q.Text)) s = s.Where(i => (i.Artist + " " + i.Title).Contains(q.Text, StringComparison.OrdinalIgnoreCase));
            var all = s.OrderBy(i => i.Artist).ThenBy(i => i.Title).ToList();
            return Task.FromResult(new MediaPageDto(all.Count, q.Skip, all.Skip(q.Skip).Take(q.Take).ToList()));
        }

        public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default) => Task.FromResult<MediaDetailDto?>(null);
        public Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default) => Task.FromResult<MediaHistoryDto?>(null);
        public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(Categories.ToList());
    }

    private static StationSession SessionWith(DemoPost post, IMediaStore media)
        => new(post.Main, post.Session.Cartwall, post.Session.Cues, media, post.Session.Log, post.Session.VoiceTracks, post.Session.Airchecks,
            isDemo: false, stationId: 1, stationCode: "DEMO", userName: "prog", access: LegacyRoles.Access(UserRole.Programmer, null), apiBase: new Uri("http://serveur.test/"));

    private static void Until(DemoPost post, Func<bool> done, int rounds = 100)
    {
        for (int i = 0; i < rounds && !done(); i++) { post.Wait(Task.Delay(5)); post.Tick(); }
    }

    [AvaloniaFact]
    public async Task A_categories_sync_reloads_the_library_tree_and_results_without_losing_the_node_the_search_or_the_selection()
    {
        await using var post = new DemoPost(1600, 900);
        var store = new SyncMediaStore();
        store.Categories.AddRange(new[] { new CategoryDto(1, 1, "GOLD", "Gold", ItemKind.Music, "#D97706", null), new CategoryDto(2, 1, "CURRENT", "Nouveautés", ItemKind.Music, "#3B82F6", null) });
        for (int i = 1; i <= 30; i++) store.Items.Add(SyncMediaStore.Item(i, $"Artiste {i:D2}", $"Titre {i:D2}", i % 2 == 0 ? 1 : 2));
        var session = SessionWith(post, store);
        string dir = Path.Combine(Path.GetTempPath(), "radio-sync-tests", Guid.NewGuid().ToString("N"));
        var screen = new MediaLibraryScreenViewModel(session, post.Clock, post.DialogService, MediaBrowserSettings.Load(Path.Combine(dir, "media-browser.json")));
        screen.IsActive = true;
        post.Wait(screen.EnsureLoadedAsync());
        var browser = screen.Browser;

        // L'operateur : la categorie Gold, une recherche, une ligne choisie.
        browser.SelectedNode = browser.Nodes.Single(n => n.Key == "cat:1");
        Until(post, () => browser.Items.Count == 15 && !browser.IsBusy);
        browser.SearchText = "Artiste 1";
        Until(post, () => browser.Items.Count == 5 && !browser.IsBusy, 200); // 10, 12, 14, 16, 18
        var node = browser.SelectedNode!;
        var row = browser.Items.Single(r => r.Id == 14);
        browser.SelectedItem = row;
        var untouched = browser.Items.Single(r => r.Id == 12);
        int visibleBefore = browser.VisibleNodes.Count;

        // Ailleurs : une categorie creee dans l'administration, un titre ajoute a Gold, un titre de Gold renomme.
        store.Categories.Add(new CategoryDto(3, 1, "ETE", "Été 2026", ItemKind.Music, "#10B981", null));
        store.Items.Add(SyncMediaStore.Item(31, "Artiste 1 bis", "Nouveau titre", 1));
        store.Items.Add(SyncMediaStore.Item(32, "Autre", "Pour l'été", 3));
        store.Items[15] = store.Items[15] with { Title = "Titre 16 (radio edit)" };
        session.Sync.Notify(new[] { SyncDomains.Categories });
        Until(post, () => browser.Nodes.Any(n => n.Key == "cat:3") && browser.Items.Any(r => r.Id == 31));

        browser.Nodes.Should().Contain(n => n.Key == "cat:3", "la categorie creee ailleurs apparait");
        browser.VisibleNodes.Count.Should().Be(visibleBefore + 1);
        browser.SelectedNode.Should().BeSameAs(node, "le noeud courant reste le meme (meme instance : l'arbre ne bouge pas)");
        browser.SearchText.Should().Be("Artiste 1", "la recherche en cours est gardee");
        browser.Items.Select(r => r.Id).Should().BeEquivalentTo(new long[] { 10, 12, 14, 16, 18, 31 });
        browser.SelectedItem.Should().BeSameAs(row, "la ligne choisie est gardee");
        browser.Items.Single(r => r.Id == 12).Should().BeSameAs(untouched, "une ligne inchangee garde son instance (defilement garde)");
        browser.Items.Single(r => r.Id == 16).Title.Should().Be("Titre 16 (radio edit)", "une ligne changee ailleurs est relue");
        browser.IsBusy.Should().BeFalse();

        // Ecran ferme : aucune requete maintenant ; a la prochaine ouverture, la mediatheque se relit.
        screen.IsActive = false;
        screen.OnDeactivated();
        int trees = store.TreeCalls, pages = store.PageCalls;
        store.Categories.Add(new CategoryDto(4, 1, "HIVER", "Hiver", ItemKind.Music, null, null));
        session.Sync.Notify(new[] { SyncDomains.Categories, SyncDomains.Media });
        Until(post, () => false, 10);
        (store.TreeCalls, store.PageCalls).Should().Be((trees, pages), "un ecran ferme ne lit rien");
        screen.IsActive = true;
        screen.OnActivated();
        Until(post, () => browser.Nodes.Any(n => n.Key == "cat:4"));
        browser.Nodes.Should().Contain(n => n.Key == "cat:4");
        browser.SelectedNode.Should().BeSameAs(node);

        // Un domaine qui ne concerne pas la mediatheque ne relit rien.
        trees = store.TreeCalls;
        session.Sync.Notify(new[] { SyncDomains.Clocks });
        Until(post, () => false, 10);
        store.TreeCalls.Should().Be(trees);
        try { Directory.Delete(dir, true); } catch (Exception) { }
    }

    [AvaloniaFact]
    public async Task A_modified_clock_shows_the_banner_instead_of_reloading_then_reloads_once_reverted()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2);
        ProgrammingTests.Settle(post, 2);
        clocks.Code.Should().Be("MATIN");

        // Ici : l'horloge est en cours de modification.
        clocks.Name = "Matinale (en cours ici)";
        clocks.IsDirty.Should().BeTrue();

        // Ailleurs (un autre poste par l'API) : la meme horloge est renommee et enregistree.
        var stored = (await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 2);
        await post.Session.Log.SaveClockAsync(stored with { Name = "Matinale (modifiée ailleurs)" });
        post.Session.Sync.Notify(new[] { SyncDomains.Clocks });
        ProgrammingTests.Settle(post, 2);

        prog.HasExternalChange.Should().BeTrue("le bandeau dit que l'horloge a change ailleurs");
        prog.ExternalChangeText.Should().Be("Modifié ailleurs (administration ou autre poste)");
        clocks.IsDirty.Should().BeTrue("rien n'est ecrase");
        clocks.Name.Should().Be("Matinale (en cours ici)");
        post.Find<Avalonia.Controls.Border>("ExternalChangeBanner")!.IsEffectivelyVisible.Should().BeTrue("le bandeau s'affiche au-dessus de l'onglet");

        // Le bandeau ne concerne que l'onglet modifie.
        prog.SelectedTab = ProgrammingTab.Rules;
        ProgrammingTests.Settle(post, 2);
        prog.HasExternalChange.Should().BeFalse();
        prog.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post, 2);
        prog.HasExternalChange.Should().BeTrue();

        // Abandonner ses modifications : l'onglet redevient propre et se relit tout de suite, l'horloge choisie gardee.
        clocks.RevertCommand.Execute(null);
        ProgrammingTests.Settle(post, 3);
        prog.HasExternalChange.Should().BeFalse();
        clocks.IsDirty.Should().BeFalse();
        clocks.Code.Should().Be("MATIN");
        clocks.Name.Should().Be("Matinale (modifiée ailleurs)", "la version enregistree ailleurs est relue");
    }

    [AvaloniaFact]
    public async Task An_untouched_tab_reloads_silently_keeping_its_selection_and_a_hidden_tab_waits_for_its_opening()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2);
        ProgrammingTests.Settle(post, 2);
        int slot = clocks.Slots.Count - 1;
        slot.Should().BeGreaterThan(0);
        clocks.SelectedSlot = clocks.Slots[slot];

        var stored = (await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 2);
        await post.Session.Log.SaveClockAsync(stored with { Name = "Matin (renommée ailleurs)" });
        post.Session.Sync.Notify(new[] { SyncDomains.Clocks });
        ProgrammingTests.Settle(post, 3);
        prog.HasExternalChange.Should().BeFalse("rien n'etait modifie ici : relu en silence");
        clocks.Name.Should().Be("Matin (renommée ailleurs)");
        clocks.Code.Should().Be("MATIN", "l'horloge choisie est gardee");
        clocks.SelectedSlotIndex.Should().Be(slot, "le creneau choisi aussi");

        // Onglet cache : relu a son ouverture seulement.
        prog.SelectedTab = ProgrammingTab.Log;
        ProgrammingTests.Settle(post, 2);
        await post.Session.Log.SaveClockAsync((await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 2) with { Name = "Matin (encore)" });
        post.Session.Sync.Notify(new[] { SyncDomains.Clocks });
        ProgrammingTests.Settle(post, 2);
        clocks.Name.Should().Be("Matin (renommée ailleurs)", "l'onglet cache attend son ouverture");
        prog.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post, 3);
        clocks.Name.Should().Be("Matin (encore)");
        clocks.Code.Should().Be("MATIN");
    }
}
