using System.Globalization;
using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Navigateur de mediatheque et fiche : recherche temporisee, chargement complet, tri local, filtres rapides, selection multiple, PFL, insertion, edition, preferences.</summary>
public class MediaBrowserTests
{
    private sealed class RecordingStore : IMediaStore
    {
        private readonly DemoMediaStore _inner = new();
        public List<MediaQueryDto> Queries { get; } = new();
        public List<(long Id, MediaUpdateRequest Req)> Updates { get; } = new();
        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => _inner.TreeAsync(ct);
        public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default) { Queries.Add(q); return _inner.PageAsync(q with { Take = Math.Min(q.Take, 10) }, ct); }
        public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default) => _inner.DetailAsync(id, ct);
        public Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default) => _inner.HistoryAsync(id, take, ct);
        public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default) { Updates.Add((id, r)); return _inner.UpdateAsync(id, r, ct); }
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => _inner.CategoriesAsync(ct);
    }

    /// <summary>Magasin a donnees maitrisees (fichiers manquants, non analyses, jamais diffuses, categorie Nouveautés) qui imite le filtrage du serveur.</summary>
    private sealed class ListStore : IMediaStore
    {
        public List<MediaItemDto> Items { get; } = new();
        public List<CategoryDto> Categories { get; } = new();
        public List<MediaQueryDto> Queries { get; } = new();
        public int MaxTake { get; set; } = 1000;

        public static MediaItemDto Item(long id, string artist, string title, int seconds, int? category = null, ItemKind kind = ItemKind.Music, bool missing = false, double? lufs = -14, int playCount = 5, int? intro = null, int? year = 2020)
        {
            int dur = seconds * 1000;
            var cues = new CuePointsDto(0, dur, intro, null, dur - 500, null, 200, 0);
            return new MediaItemDto(id, 1, kind, category, title, artist, null, year, dur, cues, lufs, $"/srv/audio/{id}.mp3", missing, DateTime.UtcNow.AddDays(-id), playCount == 0 ? null : DateTime.UtcNow.AddHours(-id), playCount, null, null);
        }

        /// <summary>Comme le serveur : une categorie contient ses sous-categories (compteur de l'arbre et page de resultats).</summary>
        public bool InCategory(int? category, int root)
        {
            for (int guard = 0; category is { } id && guard < 32; guard++)
            {
                if (id == root) return true;
                category = Categories.FirstOrDefault(c => c.Id == id)?.ParentId;
            }
            return false;
        }

        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default)
        {
            var live = Items.Where(m => !m.IsMissing).ToList();
            var nodes = new List<MediaTreeNodeDto> { new("all", null, "Tout", live.Count, Filter: "live"), new("everything", null, "Tout, manquants compris", Items.Count, Filter: "all"), new("categories", null, "Catégories", live.Count) };
            foreach (var c in Categories) nodes.Add(new MediaTreeNodeDto("cat:" + c.Id, c.ParentId is { } p ? "cat:" + p : "categories", $"{c.Code} · {c.Name}", live.Count(m => InCategory(m.CategoryId, c.Id)), CategoryId: c.Id, Kind: c.Kind, Color: c.Color));
            nodes.Add(new MediaTreeNodeDto("special", null, "États", 0));
            nodes.Add(new MediaTreeNodeDto("recent", "special", "Ajoutés depuis 7 jours", Items.Count(m => m.AddedAt >= DateTime.UtcNow.AddDays(-7)), Filter: "recent"));
            nodes.Add(new MediaTreeNodeDto("missing", "special", "Fichiers manquants", Items.Count(m => m.IsMissing), Filter: "missing"));
            return Task.FromResult(new MediaTreeDto(1, live.Count, nodes));
        }

        public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default)
        {
            Queries.Add(q);
            IEnumerable<MediaItemDto> s = Items;
            s = q.Filter switch { "missing" => s.Where(m => m.IsMissing), "recent" => s.Where(m => m.AddedAt >= DateTime.UtcNow.AddDays(-7) && !m.IsMissing), "all" => s, _ => s.Where(m => !m.IsMissing) };
            if (q.Kind is { } k) s = s.Where(m => m.Kind == k);
            if (q.CategoryId is { } c) s = s.Where(m => InCategory(m.CategoryId, c));
            if (!string.IsNullOrWhiteSpace(q.Text))
            {
                var tokens = q.Text.Split(' ', StringSplitOptions.RemoveEmptyEntries);
                s = s.Where(m => tokens.All(t => (m.Artist + " " + m.Title + " " + m.Album).Contains(t, StringComparison.OrdinalIgnoreCase)));
            }
            Func<MediaItemDto, object?> key = q.OrderBy switch { "title" => m => m.Title, "duration" => m => m.DurationMs, "year" => m => m.Year ?? 0, _ => m => m.Artist + m.Title };
            var ordered = (q.Descending ? s.OrderByDescending(key) : s.OrderBy(key)).ToList();
            return Task.FromResult(new MediaPageDto(ordered.Count, q.Skip, ordered.Skip(q.Skip).Take(Math.Min(q.Take, MaxTake)).ToList()));
        }

        public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default) => Task.FromResult<MediaDetailDto?>(null);
        public Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default) => Task.FromResult<MediaHistoryDto?>(null);
        public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(Categories);
    }

    private static ListStore ControlledStore(bool withNewCategory = true)
    {
        var store = new ListStore();
        if (withNewCategory) store.Categories.Add(new CategoryDto(1, 1, "NOUVEAUTE", "1 Nouveauté", ItemKind.Music, "#3B82F6", null));
        store.Categories.Add(new CategoryDto(2, 1, "GOLD", "Gold", ItemKind.Music, "#D97706", null));
        store.Items.Add(ListStore.Item(1, "Angèle", "Bruxelles je t'aime", 194, category: 2, playCount: 12, intro: 9000));
        store.Items.Add(ListStore.Item(2, "Dua Lipa", "Houdini", 185, category: 1, playCount: 0, lufs: null));
        store.Items.Add(ListStore.Item(3, "Stromae", "Alors on danse", 207, category: 2, playCount: 40, year: 2009));
        store.Items.Add(ListStore.Item(4, "Vianney", "D'or et d'étain", 188, category: 1, missing: true, playCount: 0));
        store.Items.Add(ListStore.Item(5, "Zaho de Sagazan", "La symphonie des éclairs", 231, category: 1, playCount: 0, intro: 12000));
        store.Items.Add(ListStore.Item(6, "Ma Radio", "Jingle top horaire", 8, kind: ItemKind.Id, playCount: 900));
        return store;
    }

    /// <summary>
    /// Dossiers comme une base mAirList reelle : « 1 MUSIQUE » (HITS, GOLD), « 1-1 MUSIQUE ELECTRO », « 8 BRUITAGES » (arme, Ambiance › foule),
    /// « 9 EMISSIONS SPECIALES » (Archives) sans rien de diffusable, et « Nouveautés » vide, reste de l'installation.
    /// </summary>
    private static ListStore HitsStore()
    {
        var store = new ListStore();
        store.Categories.AddRange(new[]
        {
            new CategoryDto(10, 1, "1_MUSIQUE", "1 MUSIQUE", ItemKind.Music, "#4A90E2", null), new CategoryDto(11, 1, "HITS", "HITS", ItemKind.Music, "#4A90E2", 10),
            new CategoryDto(12, 1, "GOLD", "GOLD", ItemKind.Music, "#4A90E2", 10), new CategoryDto(20, 1, "8_BRUITAGES", "8 BRUITAGES", ItemKind.Jingle, "#6B7280", null),
            new CategoryDto(21, 1, "ARME", "arme", ItemKind.Jingle, "#6B7280", 20), new CategoryDto(22, 1, "AMBIANCE", "Ambiance", ItemKind.Jingle, "#6B7280", 20),
            new CategoryDto(23, 1, "FOULE", "foule", ItemKind.Jingle, "#6B7280", 22), new CategoryDto(30, 1, "CURRENT", "Nouveautés", ItemKind.Music, "#3B82F6", null),
            new CategoryDto(31, 1, "1_1_MUSIQUE_ELECTRO", "1-1 MUSIQUE ELECTRO", ItemKind.Music, "#7C3AED", null), new CategoryDto(40, 1, "9_EMISSIONS_SPECIALES", "9 EMISSIONS SPECIALES", ItemKind.Music, null, null),
            new CategoryDto(41, 1, "ARCHIVES", "Archives", ItemKind.Music, null, 40),
        });
        store.Items.Add(ListStore.Item(1, "Angèle", "Bruxelles je t'aime", 194, category: 11));
        store.Items.Add(ListStore.Item(2, "Dua Lipa", "Houdini", 185, category: 11));
        store.Items.Add(ListStore.Item(3, "Téléphone", "Un autre monde", 262, category: 12));
        store.Items.Add(ListStore.Item(4, "Bruitage", "Coup de feu", 2, category: 21, kind: ItemKind.Jingle));
        store.Items.Add(ListStore.Item(5, "Bruitage", "Stade plein", 25, category: 23, kind: ItemKind.Jingle));
        store.Items.Add(ListStore.Item(6, "Martin Garrix", "Animals", 303, category: 31));
        store.Items.Add(ListStore.Item(7, "Perdu", "Fichier absent", 200, category: 41, missing: true));
        return store;
    }

    private static async Task<(MediaBrowserViewModel vm, ListStore store)> CreateHitsAsync()
    {
        var store = HitsStore();
        var vm = new MediaBrowserViewModel(store, new ManualUiClock(), new RecordingTarget(), new FakePfl(), canEdit: true);
        await vm.InitializeAsync();
        return (vm, store);
    }

    private static MediaNodeViewModel Node(MediaBrowserViewModel vm, string key) => vm.Nodes.Single(n => n.Key == key);
    private static List<string> Visible(MediaBrowserViewModel vm) => vm.VisibleNodes.Select(n => n.Key).ToList();

    private sealed class RecordingTarget : IMediaInsertTarget
    {
        public List<(long Id, bool AtEnd)> Inserted { get; } = new();
        public string Label => "cible test";
        public bool CanInsert { get; set; } = true;
        public string? Refusal;
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd, CancellationToken ct = default) { Inserted.Add((mediaItemId, atEnd)); return Task.FromResult(Refusal); }
    }

    private sealed class FakePfl : IPflPlayer
    {
        public bool IsAvailable => true;
        public bool IsPlaying { get; private set; }
        public List<long?> Played { get; } = new();
        public Task<bool> PlayAsync(PlaylistItemViewModel item, CancellationToken ct = default) { Played.Add(item.MediaItemId); IsPlaying = true; return Task.FromResult(true); }
        public void Stop() => IsPlaying = false;
    }

    private static async Task<(MediaBrowserViewModel vm, RecordingStore store, RecordingTarget target, FakePfl pfl, ManualUiClock clock)> CreateAsync(int autoLoadLimit = 10_000)
    {
        var store = new RecordingStore();
        var target = new RecordingTarget();
        var pfl = new FakePfl();
        var clock = new ManualUiClock();
        var vm = new MediaBrowserViewModel(store, clock, target, pfl, canEdit: true) { AutoLoadLimit = autoLoadLimit };
        await vm.InitializeAsync();
        return (vm, store, target, pfl, clock);
    }

    private static async Task<(MediaBrowserViewModel vm, ListStore store, RecordingTarget target, FakePfl pfl, ManualUiClock clock)> CreateControlledAsync(bool withNewCategory = true)
    {
        var store = ControlledStore(withNewCategory);
        var target = new RecordingTarget();
        var pfl = new FakePfl();
        var clock = new ManualUiClock();
        var vm = new MediaBrowserViewModel(store, clock, target, pfl, canEdit: true);
        await vm.InitializeAsync();
        return (vm, store, target, pfl, clock);
    }

    /// <summary>Un serveur qui ne repond plus, puis revient.</summary>
    private sealed class FlakyStore : IMediaStore
    {
        private readonly DemoMediaStore _inner = new();
        public bool Fail { get; set; }
        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => Fail ? throw new System.Net.Http.HttpRequestException("connexion refusée") : _inner.TreeAsync(ct);
        public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default) => Fail ? throw new System.Net.Http.HttpRequestException("connexion refusée") : _inner.PageAsync(q, ct);
        public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default) => _inner.DetailAsync(id, ct);
        public Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default) => _inner.HistoryAsync(id, take, ct);
        public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default) => _inner.UpdateAsync(id, r, ct);
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => _inner.CategoriesAsync(ct);
    }

    [Fact]
    public async Task A_failed_read_says_the_library_does_not_answer_until_it_reads_again()
    {
        var store = new FlakyStore { Fail = true };
        var vm = new MediaBrowserViewModel(store, new ManualUiClock(), null, null, canEdit: true);
        await vm.InitializeAsync();
        vm.LoadFailed.Should().BeTrue("la liste le dit en grand, avec Réessayer");
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Be("Médiathèque : connexion refusée");
        store.Fail = false;
        await vm.RefreshCommand.ExecuteAsync(null);
        vm.LoadFailed.Should().BeFalse();
        vm.HasError.Should().BeFalse();
        vm.Items.Should().NotBeEmpty();
    }

    [Fact]
    public async Task Tree_is_flattened_with_levels_and_every_page_is_loaded_automatically()
    {
        var (vm, store, _, _, _) = await CreateAsync();
        vm.Nodes.Should().Contain(n => n.Key == "all" && n.Level == 0);
        vm.Nodes.Should().Contain(n => n.Key == "cat:3" && n.Level == 0, "les dossiers de premier niveau passent a la racine, sans l'enveloppe « Catégories »");
        vm.Nodes.Should().Contain(n => n.Key == "cat:4" && n.Level == 1, "Club est sous Gold");
        vm.Nodes.Select(n => n.Key).Should().ContainInOrder("categories", "cat:3", "cat:4");
        Node(vm, "cat:4").Parent.Should().BeSameAs(Node(vm, "cat:3"));
        Node(vm, "cat:3").Parent.Should().BeNull();
        Visible(vm).Should().NotContain("categories", "l'enveloppe ne gaspille pas un niveau").And.Contain("cat:3").And.NotContain("cat:4", "tout est replie au depart");
        Node(vm, "cat:3").IsExpandable.Should().BeTrue("Gold a un sous-dossier : chevron");
        Node(vm, "cat:3").IsGroup.Should().BeFalse("un dossier n'est pas un titre de groupe");
        Node(vm, "all").IsGroup.Should().BeTrue();
        vm.SelectedNode!.Key.Should().Be("all");
        vm.Items.Should().NotBeEmpty();
        vm.Items.Count.Should().Be(vm.Total, "le complement est charge automatiquement (pages de 10 dans le magasin de test)");
        vm.IsComplete.Should().BeTrue();
        vm.HasMore.Should().BeFalse();
        store.Queries.Count.Should().Be((vm.Total + 9) / 10);
        store.Queries[0].Take.Should().Be(MediaBrowserViewModel.PageSize, "la premiere page est courte pour s'afficher vite");
        store.Queries[1].Take.Should().Be(MediaBrowserViewModel.BulkPageSize);
        store.Queries[1].Skip.Should().Be(10);
    }

    [Fact]
    public async Task Summary_gives_the_exact_count_the_total_duration_and_the_sort()
    {
        var (vm, _, _, _, _) = await CreateAsync();
        long ms = vm.Items.Sum(r => (long)r.Duration.TotalMilliseconds);
        vm.TotalDurationText.Should().Be(MediaBrowserFormat.Total(TimeSpan.FromMilliseconds(ms)));
        vm.CountText.Should().Be($"{vm.Total} éléments");
        vm.SummaryText.Should().Be($"{vm.CountText} · {vm.TotalDurationText} · tri : artiste ↑");
    }

    [Fact]
    public async Task Above_the_auto_load_limit_only_the_first_page_comes_and_load_more_appends()
    {
        var (vm, store, _, _, _) = await CreateAsync(autoLoadLimit: 15);
        vm.Total.Should().BeGreaterThan(15);
        vm.Items.Count.Should().Be(10);
        vm.IsComplete.Should().BeFalse();
        vm.HasMore.Should().BeTrue();
        vm.CountText.Should().Be($"10 chargés sur {vm.Total}");
        vm.SummaryText.Should().StartWith("10 chargés sur");
        int queries = store.Queries.Count;
        await vm.LoadMoreCommand.ExecuteAsync(null);
        vm.Items.Count.Should().Be(20);
        store.Queries.Count.Should().Be(queries + 1);
        store.Queries.Last().Skip.Should().Be(10);
    }

    [Theory]
    [InlineData(0, "0 s")]
    [InlineData(45, "45 s")]
    [InlineData(185, "3 min 05 s")]
    [InlineData(612 * 3600 + 4 * 60 + 9, "612 h 04 min")]
    public void Total_duration_is_written_for_the_status_bar(int seconds, string expected) => MediaBrowserFormat.Total(TimeSpan.FromSeconds(seconds)).Should().Be(expected);

    [Fact]
    public async Task Search_waits_200_ms_of_typing_pause_then_queries_once()
    {
        var (vm, store, _, _, clock) = await CreateAsync();
        int before = store.Queries.Count;
        vm.SearchText = "ang";
        vm.SearchText = "angè";
        vm.SearchText = "angèle";
        for (int i = 0; i < 4; i++) clock.Advance(TimeSpan.FromMilliseconds(40));
        store.Queries.Count.Should().Be(before, "160 ms : la frappe est en cours");
        clock.Advance(TimeSpan.FromMilliseconds(40));
        await Task.Delay(50);
        store.Queries.Count.Should().Be(before + 1, "200 ms : une seule requete, et tout tient dans une page");
        store.Queries.Last().Text.Should().Be("angèle");
        vm.Items.Should().OnlyContain(r => r.Artist.Contains("Angèle"));
        for (int i = 0; i < 10; i++) clock.Advance(TimeSpan.FromMilliseconds(40));
        store.Queries.Count.Should().Be(before + 1, "la temporisation ne se rearme pas toute seule");
    }

    [Fact]
    public async Task Escape_clears_the_search_first_and_requeries_at_once()
    {
        var (vm, store, _, _, clock) = await CreateAsync();
        int all = vm.Total;
        vm.SearchText = "angèle";
        for (int i = 0; i < 6; i++) clock.Advance(TimeSpan.FromMilliseconds(40));
        await Task.Delay(50);
        vm.Total.Should().BeLessThan(all);
        int queries = store.Queries.Count;
        vm.HandleEscape().Should().BeTrue("la recherche est effacee en premier");
        vm.SearchText.Should().BeEmpty();
        store.Queries.Count.Should().BeGreaterThan(queries, "sans attendre la temporisation");
        await Task.Delay(50);
        vm.Total.Should().Be(all);
        vm.HandleEscape().Should().BeFalse("plus rien a effacer : la fenetre peut se fermer");
    }

    [Fact]
    public async Task Sorting_is_local_once_everything_is_loaded_and_covers_every_column()
    {
        var (vm, store, _, _, _) = await CreateAsync();
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "kind:Music");
        await Task.Delay(30);
        store.Queries.Last().Kind.Should().Be(ItemKind.Music);
        int queries = store.Queries.Count;
        int changes = 0;
        vm.PreferencesChanged += () => changes++;

        await vm.SortCommand.ExecuteAsync("title");
        store.Queries.Count.Should().Be(queries, "tout est charge : le tri est local, sans requete");
        vm.BuildQuery(0).OrderBy.Should().Be("title");
        vm.Items.Select(r => r.Title).Should().BeInAscendingOrder(StringComparer.CurrentCulture);
        await vm.SortCommand.ExecuteAsync("title");
        vm.SortDescending.Should().BeTrue();
        vm.Items.Select(r => r.Title).Should().BeInDescendingOrder(StringComparer.CurrentCulture);
        vm.SortLabel.Should().Be("titre ↓");

        await vm.SortCommand.ExecuteAsync("category");
        vm.Items.Select(r => r.CategoryName).Should().BeInAscendingOrder(StringComparer.CurrentCulture);
        vm.BuildQuery(0).OrderBy.Should().Be("artist", "le serveur ne connait pas ce tri : la requete garde un tri sur");
        await vm.SortCommand.ExecuteAsync("playcount");
        await vm.SortCommand.ExecuteAsync("playcount");
        vm.Items.Select(r => r.PlayCount).Should().BeInDescendingOrder();
        await vm.SortCommand.ExecuteAsync("duration");
        vm.Items.Select(r => r.Duration).Should().BeInAscendingOrder();
        await vm.SortCommand.ExecuteAsync("year");
        vm.Items.Select(r => r.Year ?? 0).Should().BeInAscendingOrder();
        vm.SummaryText.Should().EndWith("tri : année ↑");
        changes.Should().Be(7, "chaque tri est memorise");
        store.Queries.Count.Should().Be(queries);
    }

    [Fact]
    public async Task Sorting_before_the_load_is_complete_requeries_when_the_server_knows_the_key()
    {
        var (vm, store, _, _, _) = await CreateAsync(autoLoadLimit: 15);
        await vm.SortCommand.ExecuteAsync("title");
        store.Queries.Last().OrderBy.Should().Be("title");
        store.Queries.Last().Descending.Should().BeFalse();
        vm.Items.Select(r => r.Title).Should().BeInAscendingOrder(StringComparer.CurrentCulture);
        int queries = store.Queries.Count;
        await vm.SortCommand.ExecuteAsync("playcount");
        store.Queries.Count.Should().Be(queries, "cle inconnue du serveur : tri local des lignes chargees");
        vm.Items.Select(r => r.PlayCount).Should().BeInAscendingOrder();
    }

    [Fact]
    public async Task Quick_filters_change_the_query_or_filter_the_loaded_rows()
    {
        var (vm, store, _, _, _) = await CreateControlledAsync();
        vm.Items.Should().HaveCount(5, "les fichiers manquants ne sont pas dans « Tout »");
        var newFilter = vm.QuickFilters.Single(f => f.Key == "new");
        newFilter.IsAvailable.Should().BeTrue();
        newFilter.Count.Should().Be(2, "compteur de la categorie Nouveautés dans l'arbre (manquant exclu)");
        vm.QuickFilters.Single(f => f.Key == "missing").Count.Should().Be(1);
        vm.QuickFilters.Single(f => f.Key == "neverplayed").Count.Should().Be(2, "sur les lignes chargees : 2 et 5 (4 est manquant, donc absent)");
        vm.QuickFilters.Single(f => f.Key == "unanalyzed").Count.Should().Be(1);

        vm.ToggleQuickFilterCommand.Execute(newFilter);
        vm.ActiveQuickFilter.Should().Be("new");
        vm.BuildQuery(0).CategoryId.Should().Be(1);
        await Task.Delay(30);
        vm.Items.Select(r => r.Id).Should().BeEquivalentTo(new long[] { 2, 5 });

        var missing = vm.QuickFilters.Single(f => f.Key == "missing");
        vm.ToggleQuickFilterCommand.Execute(missing);
        newFilter.IsSelected.Should().BeFalse("un seul filtre rapide a la fois");
        vm.BuildQuery(0).Filter.Should().Be("missing");
        vm.BuildQuery(0).CategoryId.Should().BeNull();
        await Task.Delay(30);
        vm.Items.Should().ContainSingle().Which.IsMissing.Should().BeTrue();

        vm.ToggleQuickFilterCommand.Execute(missing);
        vm.ActiveQuickFilter.Should().BeNull("un second clic retire le filtre");
        await Task.Delay(30);
        vm.Items.Should().HaveCount(5);

        int queries = store.Queries.Count;
        var never = vm.QuickFilters.Single(f => f.Key == "neverplayed");
        vm.ToggleQuickFilterCommand.Execute(never);
        store.Queries.Count.Should().Be(queries, "filtre local : aucune requete");
        vm.Items.Select(r => r.Id).Should().BeEquivalentTo(new long[] { 2, 5 });
        vm.CountText.Should().Be("2 sur 5 éléments");
        vm.ToggleQuickFilterCommand.Execute(vm.QuickFilters.Single(f => f.Key == "unanalyzed"));
        vm.Items.Should().ContainSingle().Which.Id.Should().Be(2);
        vm.Items[0].IsAnalyzed.Should().BeFalse();
        vm.Items[0].StatusHint.Should().Contain("Sonie non mesurée");
        store.Queries.Count.Should().Be(queries);
    }

    [Fact]
    public async Task The_new_releases_filter_disappears_without_a_matching_category()
    {
        var (vm, _, _, _, _) = await CreateControlledAsync(withNewCategory: false);
        vm.QuickFilters.Single(f => f.Key == "new").IsAvailable.Should().BeFalse();
        MediaBrowserViewModel.FindNewCategory(new[] { new CategoryDto(7, 1, "CURRENT", "Nouveautés", ItemKind.Music, null, null) }).Should().Be(7, "le nom suffit, accents compris");
        MediaBrowserViewModel.FindNewCategory(new[] { new CategoryDto(8, 1, "NOUVEAUTE_CLUB", "Club", ItemKind.Music, null, 9), new CategoryDto(9, 1, "NOUVEAUTE", "Nouveautés", ItemKind.Music, null, null) }).Should().Be(9, "la categorie racine gagne");
        MediaBrowserViewModel.FindNewCategory(Array.Empty<CategoryDto>()).Should().BeNull();
    }

    [Fact]
    public async Task Rows_carry_the_category_colour_and_the_written_states()
    {
        var (vm, _, _, _, _) = await CreateControlledAsync();
        vm.Items.Single(r => r.Id == 1).CategoryColor.Should().Be("#D97706");
        vm.Items.Single(r => r.Id == 1).CategoryName.Should().Be("Gold");
        vm.Items.Single(r => r.Id == 6).CategoryColor.Should().BeNull("sans categorie : la couleur du type prend le relais");
        vm.Items.Single(r => r.Id == 2).StatusHint.Should().Contain("Sonie non mesurée");
        vm.Items.Single(r => r.Id == 1).StatusHint.Should().BeEmpty();
        vm.Items.Single(r => r.Id == 1).IntroText.Should().Be("0:09");
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "everything");
        await Task.Delay(30);
        vm.Items.Single(r => r.Id == 4).StatusHint.Should().Contain("manquant");
    }

    [Fact]
    public async Task Multi_selection_inserts_in_display_order_and_skips_missing_files()
    {
        var (vm, _, target, _, _) = await CreateControlledAsync();
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "everything");
        await Task.Delay(30);
        var rows = vm.Items.Where(r => r.Id is 1 or 4 or 5).ToList();
        vm.SelectedItem = rows[0];
        vm.SetSelectedRows(new[] { rows[2], rows[0], rows[1] });
        vm.SelectionCount.Should().Be(3);
        vm.HasMultiSelection.Should().BeTrue();
        vm.SelectionText.Should().StartWith("3 sélectionnés · ");
        vm.SelectedRows.Select(r => r.Id).Should().Equal(new long[] { 1, 4, 5 }, "l'ordre affiche est retabli");

        await vm.InsertNextCommand.ExecuteAsync(null);
        target.Inserted.Should().Equal(new[] { (5L, false), (1L, false) }, "en suivant : du dernier au premier pour garder l'ordre, le manquant est ignore");
        vm.HasError.Should().BeFalse();
        vm.Status.Should().Contain("2 éléments ajoutés en suivant").And.Contain("1 fichier manquant ignoré");

        target.Inserted.Clear();
        await vm.InsertEndCommand.ExecuteAsync(null);
        target.Inserted.Should().Equal(new[] { (1L, true), (5L, true) });
        vm.Status.Should().Contain("2 éléments ajoutés en fin");

        target.Inserted.Clear();
        target.Refusal = "l'antenne est tenue par le studio B";
        await vm.InsertEndCommand.ExecuteAsync(null);
        target.Inserted.Should().HaveCount(1, "on s'arrete au premier refus");
        vm.HasError.Should().BeTrue();

        vm.SetSelectedRows(new[] { rows[1] });
        vm.SelectedItem = rows[1];
        vm.InsertNextCommand.CanExecute(null).Should().BeFalse("seul un fichier manquant est selectionne");
    }

    [Fact]
    public async Task Copy_path_uses_the_clipboard_writer_and_reports()
    {
        var (vm, _, _, _, _) = await CreateControlledAsync();
        vm.SelectedItem = vm.Items.First();
        vm.CopyPathCommand.CanExecute(null).Should().BeFalse("pas d'ecriture presse-papiers fournie");
        string? copied = null;
        vm.ClipboardWriter = t => copied = t;
        vm.CopyPathCommand.NotifyCanExecuteChanged();
        vm.CopyPathCommand.CanExecute(null).Should().BeTrue();
        vm.CopyPathCommand.Execute(null);
        copied.Should().Be(vm.Items.First().FilePath);
        vm.Status.Should().StartWith("Chemin copié : ");
        vm.SetSelectedRows(vm.Items.Take(2));
        vm.CopyPathCommand.Execute(null);
        copied.Should().Be(vm.Items[0].FilePath + Environment.NewLine + vm.Items[1].FilePath);
        vm.Status.Should().Be("2 chemins copiés");
    }

    [Fact]
    public async Task Cue_editor_and_detail_are_requested_for_the_selected_row()
    {
        var (vm, _, _, _, _) = await CreateControlledAsync();
        long cue = 0, detail = 0;
        vm.CueEditorRequested += id => cue = id;
        vm.DetailRequested += id => detail = id;
        vm.OpenCueEditorCommand.CanExecute(null).Should().BeFalse();
        vm.OpenDetailCommand.CanExecute(null).Should().BeFalse();
        vm.SelectedItem = vm.Items.Single(r => r.Id == 3);
        vm.OpenCueEditorCommand.Execute(null);
        vm.OpenDetailCommand.Execute(null);
        cue.Should().Be(3);
        detail.Should().Be(3);
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "everything");
        await Task.Delay(30);
        vm.SelectedItem = vm.Items.Single(r => r.Id == 4);
        vm.OpenCueEditorCommand.CanExecute(null).Should().BeFalse("pas d'editeur de cue sur un fichier manquant");
        vm.OpenDetailCommand.CanExecute(null).Should().BeTrue("la fiche, si : c'est la qu'on repare");
    }

    [Fact]
    public async Task Double_click_pfl_switches_rows_and_the_row_shows_the_indicator()
    {
        var (vm, _, _, pfl, clock) = await CreateControlledAsync();
        var a = vm.Items.Single(r => r.Id == 1);
        var b = vm.Items.Single(r => r.Id == 3);
        await vm.PflRowCommand.ExecuteAsync(a);
        a.IsAuditioning.Should().BeTrue();
        vm.IsPflPlaying.Should().BeTrue();
        vm.PflTitle.Should().Be(a.Title);
        vm.Status.Should().Contain("Pré-écoute").And.Contain("Ctrl+P", "la pré-écoute est Ctrl+P comme à l'antenne ; Espace ne joue rien dans une liste");
        await vm.PflRowCommand.ExecuteAsync(b);
        a.IsAuditioning.Should().BeFalse();
        b.IsAuditioning.Should().BeTrue();
        pfl.Played.Should().Equal(1L, 3L);
        await vm.PflRowCommand.ExecuteAsync(b);
        vm.IsPflPlaying.Should().BeFalse("un second double-clic sur la meme ligne arrete");
        b.IsAuditioning.Should().BeFalse();

        vm.SelectedItem = a;
        await vm.PflCommand.ExecuteAsync(null);
        a.IsAuditioning.Should().BeTrue("Espace : pre-ecoute de la ligne courante");
        pfl.Stop();
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.IsPflPlaying.Should().BeFalse("fin de lecture detectee par l'horloge UI");
        a.IsAuditioning.Should().BeFalse();
        vm.PflLabel.Should().Be("PFL");
    }

    [Fact]
    public async Task Preferences_are_applied_to_the_view_model_and_written_back()
    {
        var (vm, _, _, _, _) = await CreateControlledAsync();
        int changes = 0;
        vm.PreferencesChanged += () => changes++;
        vm.ApplySettings(new MediaBrowserSettings { SortKey = "title", SortDescending = true, DetailVisible = false });
        changes.Should().Be(0, "appliquer des preferences ne les reecrit pas");
        vm.SortKey.Should().Be("title");
        vm.SortDescending.Should().BeTrue();
        vm.IsDetailVisible.Should().BeFalse();
        vm.Items.Select(r => r.Title).Should().BeInDescendingOrder(StringComparer.CurrentCulture);
        vm.ApplySettings(new MediaBrowserSettings { SortKey = "n'importe quoi" });
        vm.SortKey.Should().Be("artist", "cle inconnue : tri par defaut");
        vm.IsDetailVisible.Should().BeTrue("les preferences par defaut montrent le volet");
        vm.ToggleDetailCommand.Execute(null);
        changes.Should().Be(1, "replier le volet a la main est memorise");
        var s = new MediaBrowserSettings();
        vm.WriteSettings(s);
        s.SortKey.Should().Be("artist");
        s.DetailVisible.Should().BeFalse();
    }

    [Fact]
    public void Settings_survive_a_round_trip_and_bad_values_are_dropped()
    {
        string path = Path.Combine(Path.GetTempPath(), "radio-tests", Guid.NewGuid().ToString("N"), "media-browser.json");
        var s = new MediaBrowserSettings { SortKey = "duration", SortDescending = true, DetailVisible = false, LeftPaneWidth = 300, StoragePath = path, HideEmptyCategories = true, ExpandedNodes = new() { "cat:20", "cat:22", "cat:20", " " } };
        s.Columns.Add(new MediaColumnLayout { Key = "title", Width = 420 });
        s.Columns.Add(new MediaColumnLayout { Key = "artist", Width = 200 });
        s.Columns.Add(new MediaColumnLayout { Key = "artist", Width = 12 });
        s.Columns.Add(new MediaColumnLayout { Key = "", Width = 80 });
        s.Save();
        var back = MediaBrowserSettings.Load(path);
        back.SortKey.Should().Be("duration");
        back.SortDescending.Should().BeTrue();
        back.DetailVisible.Should().BeFalse();
        back.LeftPaneWidth.Should().Be(300);
        back.Columns.Select(c => (c.Key, c.Width)).Should().Equal(("title", 420d), ("artist", 200d));
        back.ExpandedNodes.Should().Equal(new[] { "cat:20", "cat:22" }, "dossiers deplies dedoublonnes, cles vides retirees");
        back.HideEmptyCategories.Should().BeTrue();
        back.StoragePath.Should().Be(path);

        File.WriteAllText(path, "{ \"sortKey\": \"bogus\", \"leftPaneWidth\": 5, \"columns\": [ { \"key\": \"year\", \"width\": 99999 } ] }");
        var bad = MediaBrowserSettings.Load(path);
        bad.SortKey.Should().Be("artist");
        bad.LeftPaneWidth.Should().Be(240);
        bad.Columns.Should().BeEmpty();
        bad.ExpandedNodes.Should().BeEmpty("absent du fichier : tout replie");
        bad.HideEmptyCategories.Should().BeFalse("categories vides montrees par defaut");
        File.WriteAllText(path, "{ \"showEmptyCategories\": false }");
        MediaBrowserSettings.Load(path).HideEmptyCategories.Should().BeFalse("l'ancienne cle, ecrite a false par tous les postes, est ignoree");
        File.WriteAllText(path, "pas du json");
        MediaBrowserSettings.Load(path).SortKey.Should().Be("artist");
        Directory.Delete(Path.GetDirectoryName(path)!, recursive: true);
    }

    [Fact]
    public async Task Insert_goes_to_the_target_and_missing_files_are_refused()
    {
        var (vm, _, target, _, _) = await CreateAsync();
        vm.InsertNextCommand.CanExecute(null).Should().BeFalse("rien de selectionne");
        vm.SelectedItem = vm.Items.First(r => !r.IsMissing);
        await vm.InsertNextCommand.ExecuteAsync(null);
        await vm.InsertEndCommand.ExecuteAsync(null);
        target.Inserted.Should().Equal(new[] { (vm.SelectedItem.Id, false), (vm.SelectedItem.Id, true) });
        vm.Status.Should().Contain("ajouté").And.Contain("cible test");
        target.Refusal = "l'antenne est tenue par le studio B";
        await vm.InsertNextCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.LoadFailed.Should().BeFalse("un geste refuse n'est pas une panne de lecture : la liste ne dit pas « La médiathèque ne répond pas »");
        vm.Status.Should().Contain("studio B");

        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "missing");
        await Task.Delay(30);
        vm.SelectedItem = vm.Items.First();
        vm.SelectedItem.IsMissing.Should().BeTrue();
        vm.InsertNextCommand.CanExecute(null).Should().BeFalse("un fichier manquant ne s'insere pas");
    }

    [Fact]
    public async Task Pfl_plays_the_selected_media_and_toggles_off()
    {
        var (vm, _, _, pfl, clock) = await CreateAsync();
        vm.SelectedItem = vm.Items.First();
        await vm.PflCommand.ExecuteAsync(null);
        pfl.Played.Should().ContainSingle().Which.Should().Be(vm.SelectedItem.Id);
        vm.IsPflPlaying.Should().BeTrue();
        vm.PflLabel.Should().StartWith("PFL : ");
        pfl.Stop();
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.IsPflPlaying.Should().BeFalse();
    }

    [Fact]
    public async Task Detail_loads_edits_validates_and_saves_then_the_row_is_refreshed()
    {
        var (browser, store, _, _, _) = await CreateAsync();
        var row = browser.Items.First(r => r.Kind == ItemKind.Music);
        long saved = 0;
        var vm = new MediaDetailViewModel(store, row.Id, canEdit: true);
        vm.Saved += id => saved = id;
        await vm.LoadAsync();
        vm.IsLoaded.Should().BeTrue();
        vm.Title.Should().Be(row.Title);
        vm.Categories.Should().NotBeEmpty();
        vm.AllWeekCells.Should().HaveCount(168).And.OnlyContain(c => c.IsOn, "aucune restriction = 168 heures diffusables");
        vm.WeekSummary.Should().Contain("aucune restriction");
        vm.History.Should().NotBeEmpty();
        vm.HistorySummary.Should().Contain("passage");
        vm.CuesText.Should().Contain("début").And.Contain("enchaînement").And.NotContain("cue in").And.NotContain("segue");
        vm.MarkerLines.Select(m => m.Label).Should().Equal("Début", "Intro", "Outro", "Enchaînement", "Fin", "Fondu de sortie");
        vm.SectionItems.Select(s => s.Label).Should().Equal("Identité", "Antenne", "Diffusion", "Fichier", "Historique");
        vm.KindOptions.Single(k => k.Kind == ItemKind.Music).Name.Should().Be("Musique", "jamais « Music » a l'ecran");
        vm.IsDirty.Should().BeFalse("rien n'a change depuis le chargement");

        vm.Year = "abc";
        vm.IsDirty.Should().BeTrue("fermer demandera confirmation");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("Année");
        store.Updates.Should().BeEmpty();

        vm.Year = "1999";
        vm.Title = row.Title + " (édité)";
        vm.Category = vm.Categories.Single(c => c.Code == "GOLD");
        foreach (var c in vm.AllWeekCells.Where(c => c.Hour < 6)) c.IsOn = false;
        vm.ToggleWeekDayCommand.Execute(0); // dimanche : colonne incomplete (0-5 h fermees) -> tout ouvrir
        vm.ToggleWeekDayCommand.Execute(0); // colonne complete -> tout fermer
        vm.WeekSummary.Should().Be("108/168 heures diffusables");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        store.Updates.Should().ContainSingle();
        var req = store.Updates[0].Req;
        req.Year.Should().Be(1999);
        req.CategoryId.Should().Be(3);
        req.DaypartHoursMask.Should().Be(0xFFFFFF & ~0x3F);
        req.DaypartDaysMask.Should().Be(0x7E);
        req.WeekMask.Should().HaveLength(168);
        WeekMasks.Count(req.WeekMask).Should().Be(108);
        WeekMasks.IsAllowed(req.WeekMask, DayOfWeek.Monday, 7).Should().BeTrue();
        WeekMasks.IsAllowed(req.WeekMask, DayOfWeek.Monday, 3).Should().BeFalse();
        WeekMasks.IsAllowed(req.WeekMask, DayOfWeek.Sunday, 12).Should().BeFalse();
        saved.Should().Be(row.Id);

        await browser.RefreshItemAsync(row.Id);
        browser.Items.Single(r => r.Id == row.Id).Title.Should().EndWith("(édité)");
        browser.Items.Single(r => r.Id == row.Id).CategoryName.Should().Be("Gold");
        browser.Items.Single(r => r.Id == row.Id).CategoryColor.Should().Be("#D97706", "la couleur suit la nouvelle categorie");
    }

    [Fact]
    public async Task Read_only_detail_cannot_save()
    {
        var store = new RecordingStore();
        var vm = new MediaDetailViewModel(store, 1, canEdit: false);
        await vm.LoadAsync();
        vm.IsReadOnly.Should().BeTrue();
        vm.SaveCommand.CanExecute(null).Should().BeFalse();
    }

    [Fact]
    public async Task Playlist_target_warns_when_the_item_is_outside_its_broadcast_mask()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var main = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(main);
        var store = new RecordingStore();
        var d = (await store.DetailAsync(1))!;
        // Element 1 : diffusable seulement le lundi 12 h
        await store.UpdateAsync(1, new MediaUpdateRequest(d.Title, d.Artist, d.Album, d.AlbumArtist, d.Year, d.Genre, d.Label, d.Publisher, d.Author, d.Composer, d.Isrc, d.Language, d.Bpm, d.Mood, d.Energy, d.Comment,
            d.Kind, d.CategoryId, d.IsEnabled, d.StartDate, d.EndDate, d.DaypartHoursMask, d.DaypartDaysMask, d.GainOverrideDb, WeekMasks.Set(new string('0', 168), DayOfWeek.Monday, 12, true)));
        var monday12 = new DateTime(2026, 9, 21, 12, 30, 0);
        var target = new PlaylistInsertTarget(main, store, () => monday12);
        (await target.InsertAsync(1, atEnd: true)).Should().BeNull();
        target.LastWarning.Should().BeNull("lundi 12 h : dans le masque");
        var tuesday = new PlaylistInsertTarget(main, store, () => monday12.AddDays(1));
        (await tuesday.InsertAsync(1, atEnd: true)).Should().BeNull("l'insertion n'est jamais refusee");
        tuesday.LastWarning.Should().Contain("hors masque").And.Contain("1/168");
        (await tuesday.InsertAsync(2, atEnd: true)).Should().BeNull();
        tuesday.LastWarning.Should().BeNull("l'element 2 n'a pas de restriction");
    }

    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private sealed class RecordingAir : IAirController
    {
        public List<string> Calls { get; } = new();
        private Task<string?> Note(string s) { Calls.Add(s); return Task.FromResult<string?>(null); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> SetModeAsync(PlayoutMode mode) => Note("SetMode:" + mode);
        public Task<string?> MakeNextAsync(long entryId) => Note("MakeNext:" + entryId);
        public Task<string?> MoveAsync(long entryId, int newIndex) => Note("Move:" + entryId + ":" + newIndex);
        public Task<string?> PlayNowAsync(long entryId) => Note("PlayNow:" + entryId);
        public Task<string?> RecycleAsync(long entryId) => Note("Recycle:" + entryId);
        public Task<string?> RemoveAsync(long entryId) => Note("Remove:" + entryId);
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Note($"Insert:{mediaItemId}:{(atEnd ? "end" : "next")}");
        public Task<string?> InsertAtAsync(long mediaItemId, int index) => Note($"InsertAt:{mediaItemId}:{index}");
        public Task<string?> PauseAsync() => Note("Pause");
        public Task<string?> UnpauseAsync() => Note("Unpause");
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Note($"SetCues:{entryId}:{cues.SegueMs}");
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain:" + entryId);
    }

    // ------------------------------------------------------------------ mediatheque retravaillee : filtres par type, depot positionne

    /// <summary>
    /// « Des dossiers avec des éléments mais aucun résultat » : un élément n'a pas forcément la nature de sa catégorie (base importée, fichier rangé à la main).
    /// Un serveur d'avant le correctif pose encore cette nature sur le noeud (ListStore l'imite) : ce n'est pas un filtre, le dossier montre ce qu'il compte.
    /// </summary>
    [Fact]
    public async Task A_category_lists_everything_it_counts_whatever_the_kind_of_its_items()
    {
        var store = new ListStore();
        store.Categories.Add(new CategoryDto(7, 1, "PUB", "Publicité", ItemKind.Ad, null, null));
        store.Categories.Add(new CategoryDto(8, 1, "COMPACTES", "Compactés", ItemKind.Ad, null, 7));
        store.Items.Add(ListStore.Item(1, "Antenne", "Spot", 30, category: 7, kind: ItemKind.Ad));
        store.Items.Add(ListStore.Item(2, "Antenne", "Enchaînement", 30, category: 7, kind: ItemKind.Other));
        store.Items.Add(ListStore.Item(3, "Antenne", "Générique", 10, category: 7, kind: ItemKind.Jingle));
        store.Items.Add(ListStore.Item(4, "Antenne", "Compacté", 120, category: 8, kind: ItemKind.Other));
        var vm = new MediaBrowserViewModel(store, new ManualUiClock(), null, null, canEdit: false);
        await vm.InitializeAsync();

        var parent = vm.Nodes.Single(n => n.Dto.CategoryId == 7);
        parent.Count.Should().Be(4);
        vm.SelectedNode = parent;
        await vm.SearchAsync();
        store.Queries.Last().Kind.Should().BeNull("la nature d'une catégorie ne filtre pas ce qu'elle contient");
        vm.Items.Should().HaveCount(4);
        vm.Total.Should().Be(4);

        var child = vm.Nodes.Single(n => n.Dto.CategoryId == 8);
        vm.SelectedNode = child;
        await vm.SearchAsync();
        vm.Items.Select(r => r.Title).Should().Equal("Compacté");

        // La pastille de type choisie par l'opérateur reste un filtre, y compris dans un dossier.
        vm.SelectedNode = parent;
        vm.SetKindCommand.Execute(vm.KindChips.Single(c => c.Kind == ItemKind.Jingle));
        await vm.SearchAsync();
        vm.BuildQuery(0).Kind.Should().Be(ItemKind.Jingle);
        vm.Items.Select(r => r.Title).Should().Equal("Générique");
        vm.ActiveFilterLabel.Should().Be("Jingles");

        vm.ClearFiltersCommand.Execute(null);
        await vm.SearchAsync();
        vm.ActiveFilterLabel.Should().BeEmpty();
        vm.KindFilter.Should().BeNull();
        vm.KindChips[0].IsSelected.Should().BeTrue();
        vm.Items.Should().HaveCount(4);
    }

    /// <summary>Le dossier montre aussi ce qui est hors de sa période : la ligne le dit, un seul état à la fois, le plus utile d'abord.</summary>
    [Fact]
    public void Rows_of_the_other_kind_do_not_show_the_music_code()
    {
        var item = ListStore.Item(1, "Antenne", "Bruitage", 3, lufs: null);
        new MediaRowViewModel(item with { Kind = ItemKind.Other }, null).TypeLabel.Should().Be("AUT");
        new MediaRowViewModel(item with { Kind = ItemKind.Music }, null).TypeLabel.Should().Be("MUS");
    }

    [Fact]
    public void Rows_outside_their_period_say_so()
    {
        var now = new DateTime(2026, 6, 15, 12, 0, 0, DateTimeKind.Utc);
        var item = ListStore.Item(1, "Antenne", "Spot", 30, lufs: null);

        var expired = new MediaRowViewModel(item with { EndDate = now.AddDays(-1) }, null, nowUtc: now);
        expired.ShowExpired.Should().BeTrue();
        expired.ShowUpcoming.Should().BeFalse();
        expired.ShowUnanalyzed.Should().BeFalse("un seul état dans la colonne");
        expired.StatusHint.Should().Contain("14/06/2026").And.Contain("ne se programme plus");

        var upcoming = new MediaRowViewModel(item with { StartDate = now.AddDays(10) }, null, nowUtc: now);
        upcoming.ShowUpcoming.Should().BeTrue();
        upcoming.ShowExpired.Should().BeFalse();
        upcoming.StatusHint.Should().Contain("25/06/2026");

        var current = new MediaRowViewModel(item with { StartDate = now.AddDays(-1), EndDate = now.AddDays(1) }, null, nowUtc: now);
        current.IsExpired.Should().BeFalse();
        current.IsUpcoming.Should().BeFalse();
        current.ShowUnanalyzed.Should().BeTrue();

        var missing = new MediaRowViewModel(item with { IsMissing = true, EndDate = now.AddDays(-1) }, null, nowUtc: now);
        missing.ShowExpired.Should().BeFalse("le fichier manquant passe d'abord");
        missing.StatusHint.Should().Contain("manquant");
    }

    [Fact]
    public async Task Kind_chips_filter_the_query_and_the_tree_node_type_wins()
    {
        var store = new RecordingStore();
        var clock = new ManualUiClock();
        var vm = new MediaBrowserViewModel(store, clock, null, null, canEdit: false);
        await vm.InitializeAsync();
        vm.KindChips.Select(c => c.Label).Should().Equal("Tout", "Musique", "Jingles", "Pubs", "Infos", "Voice tracks", "Tapis", "Flux", "Commandes");
        vm.KindChips.Should().OnlyContain(c => Wording.FindBanned(c.Label).Count == 0, "plus de « IDs », « Sweepers », « Beds »");
        vm.VisibleNodes.Should().NotContain(n => MediaBrowserViewModel.IsDuplicateNode(n), "l'arbre ne repete ni les types ni les filtres rapides");
        vm.VisibleNodes.Should().Contain(n => n.Key == "all");
        // Un type present dans la demo autre que la musique, et proposé en pastille (l'arbre le liste avec son compteur)
        var kind = vm.Nodes.First(n => n.Dto.Kind is { } k && k != ItemKind.Music && n.Count > 0 && vm.KindChips.Any(c => c.Kind == k)).Dto.Kind!.Value;
        var chip = vm.KindChips.Single(c => c.Kind == kind);
        vm.SetKindCommand.Execute(chip);
        chip.IsSelected.Should().BeTrue();
        vm.KindChips.Count(c => c.IsSelected).Should().Be(1);
        vm.BuildQuery(0).Kind.Should().Be(kind);
        await Task.Delay(50);
        store.Queries.Last().Kind.Should().Be(kind, "la recherche repart avec le filtre");
        vm.Items.Should().NotBeEmpty().And.OnlyContain(r => r.Kind == kind);

        var musicNode = vm.Nodes.First(n => n.Dto.Kind == ItemKind.Music);
        vm.SelectedNode = musicNode;
        vm.BuildQuery(0).Kind.Should().Be(ItemKind.Music, "un noeud type de l'arbre l'emporte sur la pastille");
        vm.SetKindCommand.Execute(vm.KindChips[0]);
        vm.KindFilter.Should().BeNull();
        vm.IsDetailVisible.Should().BeTrue();
        vm.ToggleDetailCommand.Execute(null);
        vm.ShowDetail.Should().BeFalse();
        vm.HasTarget.Should().BeFalse();
        vm.InsertNextMenuLabel.Should().BeEmpty("sans cible, pas d'entree d'insertion dans le menu");
    }

    [Fact]
    public async Task Dropping_a_library_item_inserts_at_the_requested_position_locally_and_through_the_controller()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var main = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(main);
        var store = new RecordingStore();
        var target = new PlaylistInsertTarget(main, store);
        main.MediaDropHandler = (id, index) => target.InsertAtAsync(id, index);
        int firstQueued = main.Playlist.ToList().FindIndex(p => p.Status == ItemStatus.Queued);
        main.DropIndexForMedia(0).Should().Be(-1, "pas d'insertion avant la zone en attente");
        main.DropIndexForMedia(firstQueued + 2).Should().Be(firstQueued + 2);
        main.DropIndexForMedia(999).Should().Be(main.Playlist.Count, "au-dela de la fin : en fin");

        int count = main.Playlist.Count;
        await main.DropMediaAsync(1, firstQueued + 2);
        main.Playlist.Count.Should().Be(count + 1);
        main.Playlist[firstQueued + 2].MediaItemId.Should().Be(1);
        main.LastInfo.Should().Contain("position");

        var air = new RecordingAir();
        main.Air = air;
        await main.DropMediaAsync(7, firstQueued + 1);
        air.Calls.Should().ContainSingle().Which.Should().Be("InsertAt:7:" + (firstQueued + 1));
    }

    // ------------------------------------------------------------------ arbre : dossiers depliables, tri, categories vides

    [Fact]
    public void Sort_puts_numbers_first_then_names_then_what_a_mark_sets_aside()
    {
        var names = new[] { "Flux", "10 Archives", "2-2 Habillage club", "9 Emissions", ">Corbeille", "1-1 Musique club", "2 Habillage", "_Scripts", "1 Musique", "8 Bruitages", "Z Ajouts", "Emissions" };
        names.OrderBy(n => n, CategoryOrder.Natural).Should().Equal("1 Musique", "1-1 Musique club", "2 Habillage", "2-2 Habillage club", "8 Bruitages", "9 Emissions", "10 Archives", "Emissions", "Flux", "Z Ajouts", ">Corbeille", "_Scripts");
        CategoryOrder.Natural.Compare("arme", "Ambiance").Should().BePositive("casse ignoree : AM avant AR");
        CategoryOrder.Natural.Compare("explosion 2", "Explosion 10").Should().BeNegative("les nombres se comparent comme des nombres");
        CategoryOrder.Natural.Compare("007 x", "7 x").Should().NotBe(0, "zeros de tete : meme rang, departage stable");
        CategoryOrder.Natural.Compare("Émissions", "Fun").Should().BeNegative("accents ignores : É comme E");
        CategoryOrder.Natural.Compare("1 Musique", "1 Musique club").Should().BeNegative("le plus court d'abord");
        CategoryOrder.Natural.Compare("  Fun", "Fun").Should().NotBe(0, "departage stable");
        CategoryOrder.Natural.Compare("  Eau", "Fun").Should().BeNegative("les espaces de tete ne comptent pas");
        CategoryOrder.Natural.Compare("_Depot 2", ">Depot 10").Should().BeNegative("mis a part : classes sans leur signe, nombres par valeur");
        CategoryOrder.Natural.Compare("Zèbre", "_Avant").Should().BeNegative("un signe met a part, meme devant la derniere lettre");
    }

    [Fact]
    public void Filter_matches_every_word_of_the_path_without_case_nor_accents()
    {
        string key = CategoryOrder.Fold("8 Bruitages › Éclats de voix");
        CategoryOrder.MatchesFilter(key, "eclats").Should().BeTrue();
        CategoryOrder.MatchesFilter(key, "BRUIT voix").Should().BeTrue("les mots se cherchent dans tout le chemin");
        CategoryOrder.MatchesFilter(key, "bruit orage").Should().BeFalse();
        CategoryOrder.MatchesFilter(key, "   ").Should().BeTrue();
    }

    [Fact]
    public void Flatten_lifts_the_categories_wrapper_and_sorts_sibling_categories_naturally()
    {
        MediaTreeNodeDto Cat(int id, string name, int? parent = null) => new("cat:" + id, parent is { } p ? "cat:" + p : "categories", $"C{id} · {name}", 1, CategoryId: id);
        var dtos = new List<MediaTreeNodeDto>
        {
            new("all", null, "Tout", 10, Filter: "live"), new("categories", null, "Catégories", 10),
            Cat(1, "Flux"), Cat(2, "9 Emissions"), Cat(3, "10 Archives"), Cat(4, "1-1 Musique club"), Cat(5, "2 Habillage"), Cat(6, "1 Musique"), Cat(7, "_Scripts"),
            Cat(8, "8 Bruitages"), Cat(9, "explosion 10", 8), Cat(10, "arme", 8), Cat(11, "Ambiance", 8), Cat(12, "explosion 2", 8),
            new("folders", null, "Dossiers", 2), new("fol:1", "folders", "Dossier 10", 1, FolderId: 1), new("fol:2", "folders", "dossier 2", 1, FolderId: 2),
            new("special", null, "États", 3), new("expired", "special", "Périmés (date de fin passée)", 3, Filter: "expired"),
        };
        var flat = MediaBrowserViewModel.Flatten(dtos);
        flat.Select(n => n.DisplayLabel).Should().Equal("Tout", "Catégories", "1 Musique", "1-1 Musique club", "2 Habillage", "8 Bruitages", "Ambiance", "arme", "explosion 2", "explosion 10",
            "9 Emissions", "10 Archives", "Flux", "_Scripts", "Dossiers", "dossier 2", "Dossier 10", "États", "Périmés (date de fin passée)");
        flat.Single(n => n.Key == "cat:6").Level.Should().Be(0, "dossier de premier niveau : a la racine");
        flat.Single(n => n.Key == "cat:6").Parent.Should().BeNull();
        flat.Single(n => n.Key == "cat:10").Level.Should().Be(1);
        flat.Single(n => n.Key == "cat:10").Parent!.Key.Should().Be("cat:8");
        flat.Single(n => n.Key == "cat:8").Children.Select(c => c.DisplayLabel).Should().Equal("Ambiance", "arme", "explosion 2", "explosion 10");
        flat.Single(n => n.Key == "cat:10").Indent.Should().Be(MediaNodeViewModel.IndentStep);
        flat.Single(n => n.Key == "expired").Level.Should().Be(1, "les autres noeuds gardent leur niveau");
        flat.Single(n => n.Key == "categories").Children.Should().BeEmpty("l'enveloppe ne s'affiche pas");
    }

    [Fact]
    public async Task The_tree_starts_collapsed_on_the_top_level_hits_folders_and_folders_expand_and_collapse()
    {
        var (vm, _) = await CreateHitsAsync();
        Visible(vm).Should().Equal(new[] { "all", "everything", "cat:10", "cat:31", "cat:20", "cat:40", "cat:30" }, "les dossiers de premier niveau seulement, en tri naturel, les vides compris (montres attenues par defaut)");
        vm.ShowEmptyCategories = false; // la suite ne regarde que les dossiers pleins
        vm.Nodes.Where(n => n.IsCategory).Should().OnlyContain(n => !n.IsExpanded, "tout est replie au depart");
        Node(vm, "cat:10").IsExpandable.Should().BeTrue();
        Node(vm, "cat:31").IsExpandable.Should().BeFalse("pas de sous-dossier : pas de chevron");
        Node(vm, "cat:20").Count.Should().Be(2, "un dossier compte ses sous-dossiers");
        Node(vm, "cat:20").ExpandLabel.Should().Be("Déplier 8 BRUITAGES");
        int changes = 0;
        vm.PreferencesChanged += () => changes++;

        vm.ToggleExpandCommand.Execute(Node(vm, "cat:20"));
        Node(vm, "cat:20").IsExpanded.Should().BeTrue();
        Node(vm, "cat:20").ExpandLabel.Should().Be("Replier 8 BRUITAGES");
        Visible(vm).Should().Equal(new[] { "all", "everything", "cat:10", "cat:31", "cat:20", "cat:22", "cat:21" }, "les enfants directs, « Ambiance » avant « arme »");
        vm.ToggleExpandCommand.Execute(Node(vm, "cat:22"));
        Visible(vm).Should().Equal("all", "everything", "cat:10", "cat:31", "cat:20", "cat:22", "cat:23", "cat:21");
        changes.Should().Be(2, "chaque depliage est memorise");

        vm.ToggleExpandCommand.Execute(Node(vm, "cat:20"));
        Visible(vm).Should().Equal("all", "everything", "cat:10", "cat:31", "cat:20");
        Node(vm, "cat:22").IsExpanded.Should().BeTrue("un sous-dossier garde son etat sous un parent replie");
        vm.ToggleExpandCommand.Execute(Node(vm, "cat:20"));
        Visible(vm).Should().ContainInOrder("cat:20", "cat:22", "cat:23", "cat:21");
        vm.SetExpanded(Node(vm, "cat:31"), true);
        Node(vm, "cat:31").IsExpanded.Should().BeFalse("une feuille ne se deplie pas");

        // Clavier : ← / → comme un arbre Windows
        vm.SelectedNode = Node(vm, "cat:23");
        await Task.Delay(30);
        vm.Items.Should().ContainSingle().Which.Id.Should().Be(5);
        vm.TreeRight().Should().BeFalse("→ sur une feuille : la vue passe aux resultats");
        vm.TreeLeft().Should().BeTrue();
        vm.SelectedNode!.Key.Should().Be("cat:22", "← sur une feuille : remonte au dossier parent");
        vm.TreeLeft().Should().BeTrue();
        Node(vm, "cat:22").IsExpanded.Should().BeFalse("← sur un dossier deplie : le replie");
        vm.TreeRight().Should().BeTrue();
        Node(vm, "cat:22").IsExpanded.Should().BeTrue("→ sur un dossier replie : le deplie");
        vm.TreeRight().Should().BeTrue();
        vm.SelectedNode!.Key.Should().Be("cat:23", "→ sur un dossier deplie : son premier enfant");
        vm.SelectedNode = Node(vm, "cat:10");
        vm.TreeLeft().Should().BeFalse("dossier de premier niveau replie : rien au-dessus");

        // Replier le dossier du noeud courant ramene la selection sur lui ; la liste montre tout le dossier, sous-dossiers compris
        vm.SelectedNode = Node(vm, "cat:21");
        vm.SetExpanded(Node(vm, "cat:20"), false);
        vm.SelectedNode!.Key.Should().Be("cat:20");
        await Task.Delay(30);
        vm.BuildQuery(0).CategoryId.Should().Be(20);
        vm.Items.Select(r => r.Id).Should().BeEquivalentTo(new long[] { 4, 5 });
    }

    [Fact]
    public async Task Categories_without_anything_on_air_are_shown_dimmed_by_default_can_be_hidden_and_stay_usable()
    {
        var (vm, store) = await CreateHitsAsync();
        Node(vm, "cat:30").IsEmptySubtree.Should().BeTrue();
        Node(vm, "cat:40").IsEmptySubtree.Should().BeTrue("son seul sous-dossier n'a qu'un fichier manquant");
        Node(vm, "cat:20").IsEmptySubtree.Should().BeFalse();
        vm.ShowEmptyCategories.Should().BeTrue("montrees par defaut depuis le 2026-11-07 : une station qui demarre a surtout des categories vides");
        Visible(vm).Should().Equal(new[] { "all", "everything", "cat:10", "cat:31", "cat:20", "cat:40", "cat:30" }, "« 9 EMISSIONS SPECIALES » puis « Nouveautés », en tri naturel");
        Node(vm, "cat:40").IsExpandable.Should().BeTrue("son sous-dossier vide se montre aussi");
        int changes = 0;
        vm.PreferencesChanged += () => changes++;

        vm.ShowEmptyCategories = false;
        changes.Should().Be(1, "la case est memorisee");
        Visible(vm).Should().NotContain(new[] { "cat:30", "cat:40", "cat:41" });
        Node(vm, "cat:40").IsExpandable.Should().BeFalse();

        // Le filtre rapide « Nouveautés » marche sans son noeud dans l'arbre
        var news = vm.QuickFilters.Single(f => f.Key == "new");
        news.IsAvailable.Should().BeTrue();
        news.Count.Should().Be(0);
        vm.ToggleQuickFilterCommand.Execute(news);
        vm.BuildQuery(0).CategoryId.Should().Be(30);
        vm.TargetCategoryName.Should().Be("Nouveautés", "les fichiers ajoutes sous ce filtre vont dans la categorie, meme masquee");
        vm.ToggleQuickFilterCommand.Execute(news);

        // Choisie par programme, une categorie vide masquee s'affiche (dossiers parents deplies) et reste la tant qu'elle est courante
        MediaNodeViewModel? revealed = null;
        vm.NodeRevealRequested += n => revealed = n;
        vm.SelectedNode = Node(vm, "cat:41");
        Visible(vm).Should().ContainInOrder("cat:40", "cat:41");
        Node(vm, "cat:40").IsExpanded.Should().BeTrue();
        revealed!.Key.Should().Be("cat:41");

        // Un fichier arrive dans une categorie vide : elle apparait au rafraichissement suivant ; la vide qui n'est plus courante s'en va
        vm.SelectedNode = Node(vm, "all");
        store.Items.Add(ListStore.Item(8, "Clara Luciani", "Respire encore", 213, category: 30));
        await vm.RefreshTreeAsync();
        Visible(vm).Should().Contain("cat:30").And.NotContain("cat:41").And.NotContain("cat:40");
        news.Count.Should().Be(1);
    }

    [Fact]
    public async Task Expanded_folders_survive_a_refresh_and_a_rebuild_of_the_tree_and_are_remembered()
    {
        var (vm, store) = await CreateHitsAsync();
        vm.SetExpanded(Node(vm, "cat:10"), true);
        vm.SelectedNode = Node(vm, "cat:12");
        await Task.Delay(30);
        await vm.RefreshTreeAsync();
        Node(vm, "cat:10").IsExpanded.Should().BeTrue();
        Visible(vm).Should().ContainInOrder("cat:10", "cat:12", "cat:11");
        var before = Node(vm, "cat:10");

        store.Categories.Add(new CategoryDto(13, 1, "RECURRENTS", "RECURRENTS", ItemKind.Music, null, 10));
        store.Items.Add(ListStore.Item(9, "Stromae", "Alors on danse", 207, category: 13));
        await vm.RefreshTreeAsync();
        Node(vm, "cat:10").Should().NotBeSameAs(before, "un noeud nouveau : l'arbre est rebati");
        Node(vm, "cat:10").IsExpanded.Should().BeTrue("les dossiers deplies sont retrouves par cle");
        Visible(vm).Should().ContainInOrder("cat:10", "cat:12", "cat:11", "cat:13");
        vm.SelectedNode!.Key.Should().Be("cat:12");
        vm.VisibleNodes.Should().Contain(vm.SelectedNode);

        // Preferences du poste : dossiers deplies et case des categories vides
        var s = new MediaBrowserSettings();
        vm.ShowEmptyCategories = false;
        vm.WriteSettings(s);
        s.ExpandedNodes.Should().Equal("cat:10");
        s.HideEmptyCategories.Should().BeTrue();
        var (other, _) = await CreateHitsAsync();
        other.ApplySettings(new MediaBrowserSettings { ExpandedNodes = new() { "cat:20", "cat:22" } });
        Visible(other).Should().ContainInOrder("cat:20", "cat:22", "cat:23", "cat:21");
        Node(other, "cat:10").IsExpanded.Should().BeFalse();
        other.ShowEmptyCategories.Should().BeTrue("rien dans les preferences : montrees par defaut");
        other.ApplySettings(new MediaBrowserSettings { HideEmptyCategories = true });
        other.ShowEmptyCategories.Should().BeFalse();
    }

    [Fact]
    public async Task Selecting_a_node_hidden_in_a_collapsed_folder_expands_its_ancestors()
    {
        var (vm, store) = await CreateHitsAsync();
        MediaNodeViewModel? revealed = null;
        int changes = 0;
        vm.NodeRevealRequested += n => revealed = n;
        vm.PreferencesChanged += () => changes++;
        Visible(vm).Should().NotContain("cat:23");

        vm.SelectedNode = Node(vm, "cat:23");
        Node(vm, "cat:20").IsExpanded.Should().BeTrue();
        Node(vm, "cat:22").IsExpanded.Should().BeTrue();
        Visible(vm).Should().ContainInOrder("cat:20", "cat:22", "cat:23", "cat:21");
        revealed.Should().BeSameAs(Node(vm, "cat:23"), "la vue fait defiler l'arbre jusqu'a lui");
        changes.Should().Be(1, "les dossiers ouverts pour lui sont memorises");
        await Task.Delay(30);
        store.Queries.Last().CategoryId.Should().Be(23);
        vm.Items.Should().ContainSingle().Which.Title.Should().Be("Stade plein");

        // Un dossier montre ses sous-dossiers : un ajout dans « arme » entre dans la liste de « 8 BRUITAGES »
        vm.SelectedNode = Node(vm, "cat:20");
        await Task.Delay(30);
        vm.Matches(Detail(50, 21)).Should().BeTrue();
        vm.Matches(Detail(51, 11)).Should().BeFalse();
        revealed = null;
        vm.SelectedNode = Node(vm, "everything");
        revealed.Should().BeNull("un noeud deja affiche ne fait rien defiler");
    }

    private static MediaDetailDto Detail(long id, int category) => new(id, 1, ItemKind.Jingle, category, null, "Titre", "Artiste", null, null, null, null, null, null, null, null, null, null, null, null, null, null,
        true, false, null, null, 0, 0, null, $"/srv/audio/{id}.mp3", 1000, 2000, 44100, 2, null, "mp3", null, null, null, null, null,
        new CuePointsDto(0, 2000, null, null, 1500, null, 200, 0), DateTime.UtcNow, DateTime.UtcNow, null, 0, new List<string>());

}
