using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Mediatheque vue du client : arbre avec compteurs, pages filtrees et triees, fiche, historique, mise a jour.</summary>
public sealed class MediaLibraryServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly int _classiques, _current, _club;
    private readonly long _hit, _old, _missing, _jingle;

    public MediaLibraryServiceTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var station = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(station);
        db.SaveChanges();
        _stationId = station.Id;
        var classiques = new Category { StationId = _stationId, Code = "CLASSIQUES", Name = "Classiques", Kind = ItemKind.Music, SortOrder = 1 };
        var current = new Category { StationId = _stationId, Code = "CURRENT", Name = "Nouveautés", Kind = ItemKind.Music, SortOrder = 0 };
        db.Categories.AddRange(classiques, current);
        db.SaveChanges();
        var club = new Category { StationId = _stationId, Code = "CLUB", Name = "Club", Kind = ItemKind.Music, ParentId = classiques.Id, SortOrder = 2 };
        db.Categories.Add(club);
        db.SaveChanges();
        _classiques = classiques.Id; _current = current.Id; _club = club.Id;
        var folder = new VirtualFolder { StationId = _stationId, Name = "Sélection", Path = "/Sélection" };
        db.VirtualFolders.Add(folder);
        db.SaveChanges();

        MediaItem Item(string artist, string title, int? cat, ItemKind kind = ItemKind.Music, bool missing = false, bool enabled = true, DateTime? added = null) => new()
        {
            StationId = _stationId,
            CategoryId = cat,
            Kind = kind,
            Title = title,
            Artist = artist,
            FilePath = $"/m/{title}.mp3",
            FilePathHash = title,
            DurationMs = 180_000,
            SearchText = RadioDbContext.NormalizeSearchText(artist, title),
            IsMissing = missing,
            IsEnabled = enabled,
            AddedAt = added ?? DateTime.UtcNow.AddDays(-30),
            Year = 2020,
        };
        var hit = Item("Angèle", "Bruxelles", _current, added: DateTime.UtcNow.AddDays(-1));
        var old = Item("Téléphone", "Un autre monde", _classiques);
        var clubItem = Item("DJ Goja", "Mi Chico", _club);
        var missing = Item("Perdu", "Fichier absent", _current, missing: true);
        var disabled = Item("Dormant", "Hors diffusion", _classiques, enabled: false);
        var jingle = Item("Antenne", "Jingle top", null, ItemKind.Jingle);
        db.MediaItems.AddRange(hit, old, clubItem, missing, disabled, jingle);
        db.SaveChanges();
        _hit = hit.Id; _old = old.Id; _missing = missing.Id; _jingle = jingle.Id;
        db.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = folder.Id, MediaItemId = hit.Id });
        var t = DateTime.UtcNow;
        db.AsRun.AddRange(
            new AsRunEntry { StationId = _stationId, MediaItemId = hit.Id, Kind = ItemKind.Music, Title = "Bruxelles", Artist = "Angèle", StartedAtUtc = t.AddDays(-1), EndedAtUtc = t.AddDays(-1).AddMinutes(3), PlayedMs = 180_000, Source = "server", ClientKey = "a" },
            new AsRunEntry { StationId = _stationId, MediaItemId = hit.Id, Kind = ItemKind.Music, Title = "Bruxelles", Artist = "Angèle", StartedAtUtc = t.AddDays(-10), EndedAtUtc = t.AddDays(-10).AddMinutes(3), PlayedMs = 170_000, Source = "client", HolderName = "Studio 1", ClientKey = "b" },
            new AsRunEntry { StationId = _stationId, MediaItemId = hit.Id, Kind = ItemKind.Music, Title = "Bruxelles", Artist = "Angèle", StartedAtUtc = t.AddDays(-40), PlayedMs = 180_000, Source = "server", ClientKey = "c" });
        hit.PlayCount = 3; hit.LastPlayedAt = t.AddDays(-1);
        db.SaveChanges();
    }

    private RadioDbContext Db() => new(_options);
    private MediaLibraryService Service() => new(Db);

    [Fact]
    public async Task Tree_counts_categories_with_children_folders_kinds_and_special_states()
    {
        var tree = await Service().TreeAsync(_stationId);
        tree.Total.Should().Be(4, "hit, old, club, jingle ; le manquant et le desactive sont exclus");
        var nodes = tree.Nodes.ToDictionary(n => n.Key);
        nodes["cat:" + _classiques].Count.Should().Be(2, "Classiques compte Club, sa sous-categorie");
        nodes["cat:" + _club].ParentKey.Should().Be("cat:" + _classiques);
        nodes["cat:" + _current].Count.Should().Be(1, "le manquant ne compte pas");
        nodes.Should().ContainKey("folders");
        nodes.Values.Single(n => n.FolderId != null).Count.Should().Be(1);
        nodes["kind:Jingle"].Count.Should().Be(1);
        nodes["missing"].Count.Should().Be(1);
        nodes["disabled"].Count.Should().Be(1);
        nodes["recent"].Count.Should().Be(1);
    }

    [Fact]
    public async Task Pages_filter_sort_and_count_the_total()
    {
        var svc = Service();
        var all = await svc.PageAsync(_stationId, new MediaQueryDto(OrderBy: "title", Take: 2));
        all.Total.Should().Be(4);
        all.Items.Should().HaveCount(2);
        all.Items.Select(i => i.Title).Should().BeInAscendingOrder();
        var page2 = await svc.PageAsync(_stationId, new MediaQueryDto(OrderBy: "title", Skip: 2, Take: 2));
        page2.Items.Should().HaveCount(2);
        page2.Items.Select(i => i.Id).Should().NotIntersectWith(all.Items.Select(i => i.Id));

        (await svc.PageAsync(_stationId, new MediaQueryDto(CategoryId: _club))).Items.Should().ContainSingle(i => i.Title == "Mi Chico");
        var classiques = await svc.PageAsync(_stationId, new MediaQueryDto(CategoryId: _classiques));
        classiques.Items.Select(i => i.Title).Should().BeEquivalentTo(new[] { "Un autre monde", "Mi Chico" }, "un dossier montre aussi ses sous-dossiers, comme son compteur dans l'arbre");
        classiques.Total.Should().Be(2);
        MediaLibraryService.SelfAndDescendants(1, new (int, int?)[] { (1, null), (2, 1), (3, 2), (4, null), (5, 5), (6, 3), (3, 6) }).Should().Equal(1, 2, 3, 6);
        (await svc.PageAsync(_stationId, new MediaQueryDto(Kind: ItemKind.Jingle))).Items.Should().ContainSingle(i => i.Id == _jingle);
        (await svc.PageAsync(_stationId, new MediaQueryDto(Filter: "missing"))).Items.Should().ContainSingle(i => i.Id == _missing);
        (await svc.PageAsync(_stationId, new MediaQueryDto(Filter: "disabled"))).Items.Should().ContainSingle(i => i.Title == "Hors diffusion");
        (await svc.PageAsync(_stationId, new MediaQueryDto(Filter: "all"))).Total.Should().Be(6);
        (await svc.PageAsync(_stationId, new MediaQueryDto(Text: "angele brux"))).Items.Should().ContainSingle(i => i.Id == _hit, "tous les mots, sans accents");
        (await svc.PageAsync(_stationId, new MediaQueryDto(Text: "introuvable"))).Total.Should().Be(0);
    }

    private MediaItem Extra(string title, int? cat, ItemKind kind, DateTime? start = null, DateTime? end = null) => new()
    {
        StationId = _stationId,
        CategoryId = cat,
        Kind = kind,
        Title = title,
        Artist = "Antenne",
        FilePath = $"/m/{title}.mp3",
        FilePathHash = title,
        DurationMs = 30_000,
        SearchText = RadioDbContext.NormalizeSearchText("Antenne", title),
        AddedAt = DateTime.UtcNow.AddDays(-30),
        StartDate = start,
        EndDate = end,
    };

    /// <summary>
    /// « Des dossiers avec des elements mais aucun resultat » : un element n'a pas forcement la nature de sa categorie (base importee, fichier range a la
    /// main) et peut etre hors de sa periode de diffusion. Le poste envoie les criteres du noeud tels quels : la liste doit montrer ce que le compteur annonce.
    /// </summary>
    [Fact]
    public async Task Every_tree_node_lists_exactly_what_it_counts()
    {
        var past = DateTime.UtcNow.AddMonths(-3);
        int spots, campaign, upcoming;
        using (var db = Db())
        {
            var ads = new Category { StationId = _stationId, Code = "PUB", Name = "Publicité", Kind = ItemKind.Ad, SortOrder = 3 };
            var ended = new Category { StationId = _stationId, Code = "ETE", Name = "Campagne d'été", Kind = ItemKind.Ad, SortOrder = 4 };
            var later = new Category { StationId = _stationId, Code = "FETES", Name = "Fêtes", Kind = ItemKind.Jingle, SortOrder = 5 };
            db.Categories.AddRange(ads, ended, later);
            db.SaveChanges();
            var sub = new Category { StationId = _stationId, Code = "COMPACTES", Name = "Compactés", Kind = ItemKind.Ad, ParentId = ads.Id, SortOrder = 6 };
            db.Categories.Add(sub);
            db.SaveChanges();
            spots = ads.Id; campaign = ended.Id; upcoming = later.Id;
            db.MediaItems.AddRange(
                Extra("Spot garage", ads.Id, ItemKind.Ad),
                Extra("Enchainement pub", ads.Id, ItemKind.Other),
                Extra("Generique pub", ads.Id, ItemKind.Jingle),
                Extra("Compacte matin", sub.Id, ItemKind.Other),
                Extra("Spot soldes", ended.Id, ItemKind.Ad, past.AddDays(-7), past),
                Extra("Spot plage", ended.Id, ItemKind.Other, null, past),
                Extra("Jingle reveillon", later.Id, ItemKind.Jingle, DateTime.UtcNow.AddMonths(2)));
            db.SaveChanges();
        }

        var svc = Service();
        var tree = await svc.TreeAsync(_stationId);
        var nodes = tree.Nodes.Where(n => n.CategoryId is not null || n.FolderId is not null || n.Filter is not null || n.Key.StartsWith("kind:", StringComparison.Ordinal)).ToList();
        nodes.Should().HaveCountGreaterThan(10);
        foreach (var n in nodes)
        {
            var page = await svc.PageAsync(_stationId, new MediaQueryDto(Kind: n.Kind, CategoryId: n.CategoryId, FolderId: n.FolderId, Filter: n.Filter, Take: 500));
            page.Total.Should().Be(n.Count, $"le noeud « {n.Label} » annonce {n.Count} élément(s)");
            page.Items.Should().HaveCount(n.Count, $"le noeud « {n.Label} » doit les montrer");
        }
        tree.Nodes.Single(n => n.CategoryId == spots).Count.Should().Be(4);
        tree.Nodes.Single(n => n.CategoryId == campaign).Count.Should().Be(2);
        tree.Nodes.Single(n => n.CategoryId == upcoming).Count.Should().Be(1);

        // Le type choisi par l'operateur reste un filtre, y compris dans un dossier.
        (await svc.PageAsync(_stationId, new MediaQueryDto(Kind: ItemKind.Other, CategoryId: spots))).Items.Select(i => i.Title).Should().BeEquivalentTo("Enchainement pub", "Compacte matin");

        // La recherche d'antenne (GET S/media/search, CLI) s'en tient aux elements diffusables aujourd'hui.
        using var check = Db();
        (await MediaSearch.RunAsync(check, new MediaSearchRequest(_stationId, CategoryId: campaign))).Should().BeEmpty("période de diffusion passée");
        (await MediaSearch.RunAsync(check, new MediaSearchRequest(_stationId, CategoryId: upcoming))).Should().BeEmpty("période de diffusion à venir");
    }

    /// <summary>Le total ne s'arrete pas a la taille maximale d'une page : le poste charge la liste jusqu'a ce total, et le compteur de l'arbre le dit aussi.</summary>
    [Fact]
    public async Task Page_total_is_not_capped_at_one_thousand()
    {
        int big;
        using (var db = Db())
        {
            var cat = new Category { StationId = _stationId, Code = "GROS", Name = "Gros dossier", Kind = ItemKind.Music, SortOrder = 7 };
            db.Categories.Add(cat);
            db.SaveChanges();
            big = cat.Id;
            db.MediaItems.AddRange(Enumerable.Range(0, 1_203).Select(i => Extra($"Titre {i:0000}", big, ItemKind.Music)));
            db.SaveChanges();
        }

        var svc = Service();
        (await svc.TreeAsync(_stationId)).Nodes.Single(n => n.CategoryId == big).Count.Should().Be(1_203);
        var first = await svc.PageAsync(_stationId, new MediaQueryDto(CategoryId: big, OrderBy: "title", Take: 200));
        first.Total.Should().Be(1_203);
        first.Items.Should().HaveCount(200);
        var last = await svc.PageAsync(_stationId, new MediaQueryDto(CategoryId: big, OrderBy: "title", Skip: 1_200, Take: 500));
        last.Items.Select(i => i.Title).Should().Equal("Titre 1200", "Titre 1201", "Titre 1202");
        (await svc.SearchAsync(new MediaSearchRequest(_stationId, CategoryId: big, Take: 10))).Total.Should().Be(1_203);
    }

    /// <summary>La liste ne lit pas la forme d'onde, mais une ligne reste identique a celle de la fiche complete, reperes compris.</summary>
    [Fact]
    public async Task Page_rows_match_the_full_record_without_reading_the_waveform()
    {
        long id;
        using (var db = Db())
        {
            var m = Extra("Reperes complets", _current, ItemKind.Music, DateTime.UtcNow.AddDays(-1), DateTime.UtcNow.AddDays(1));
            m.Album = "Album"; m.Year = 2001; m.LoudnessLufs = -14.5; m.PlayCount = 7; m.LastPlayedAt = DateTime.UtcNow.AddHours(-2); m.WaveformPeaks = new byte[] { 1, 2, 3 };
            m.AutoCueInMs = 100; m.AutoCueOutMs = 29_000; m.IntroEndMs = 8_000; m.Intro2Ms = 4_000; m.Intro3Ms = 6_000; m.AutoOutroStartMs = 25_000; m.AutoSegueMs = 28_000; m.AutoFadeInMs = 50; m.FadeOutMs = 900;
            m.ReplayGainDb = -2.5; m.AutoHookInMs = 10_000; m.AutoHookOutMs = 20_000; m.HookFadeMs = 300; m.LoopInMs = 1_000; m.LoopOutMs = 2_000; m.AnchorMs = 3_000;
            db.MediaItems.Add(m);
            db.SaveChanges();
            id = m.Id;
        }
        using var read = Db();
        var full = await read.MediaItems.AsNoTracking().SingleAsync(m => m.Id == id);
        var row = (await Service().PageAsync(_stationId, new MediaQueryDto(Text: "reperes complets"))).Items.Should().ContainSingle().Subject;
        row.Should().BeEquivalentTo(MediaSearch.ToDto(full) with { SecondaryCategoryIds = Array.Empty<int>() }, "une page rend aussi les categories secondaires (contrat 1.33), vides ici");
        row.Cues.AnchorMs.Should().Be(3_000);
    }

    [Fact]
    public async Task Detail_and_history_aggregate_plays()
    {
        var svc = Service();
        var d = await svc.DetailAsync(_hit);
        d.Should().NotBeNull();
        d!.CategoryName.Should().Be("Nouveautés");
        d.Folders.Should().ContainSingle().Which.Should().Contain("Sélection");
        d.Cues.CueOutMs.Should().Be(180_000);
        var h = await svc.HistoryAsync(_hit, 10);
        h.Should().NotBeNull();
        h!.PlayCount.Should().Be(3);
        h.Last7Days.Should().Be(1);
        h.Last30Days.Should().Be(2);
        h.Entries.Should().HaveCount(3).And.BeInDescendingOrder(e => e.StartedAtUtc);
        h.Entries[1].Source.Should().Be("client");
        (await svc.DetailAsync(999_999)).Should().BeNull();
    }

    [Fact]
    public async Task Update_writes_editable_fields_rebuilds_search_text_and_validates()
    {
        var svc = Service();
        var before = (await svc.DetailAsync(_old))!;
        var req = new MediaUpdateRequest("Un autre monde (live)", "Téléphone", "Album", null, 1984, "Rock", "Virgin", null, "Aubert", "Aubert / Bertignac", "frz038400123", "fr", 128, "énergique", 8, "classique",
            ItemKind.Music, _club, true, null, null, 0, 0, -1.5);
        var after = await svc.UpdateAsync(_old, req);
        after.Title.Should().Be("Un autre monde (live)");
        after.CategoryId.Should().Be(_club);
        after.CategoryName.Should().Be("Club");
        after.Isrc.Should().Be("FRZ038400123");
        after.GainOverrideDb.Should().Be(-1.5);
        after.UpdatedAt.Should().BeAfter(before.UpdatedAt);

        // Masque 168 h (ADR-0028)
        after.WeekMask.Should().BeNull("aucune restriction");
        string mask = WeekMasks.Set(WeekMasks.Full, DayOfWeek.Sunday, 3, false);
        (await svc.UpdateAsync(_old, req with { WeekMask = mask })).WeekMask.Should().Be(mask);
        (await svc.UpdateAsync(_old, req with { WeekMask = WeekMasks.Full })).WeekMask.Should().BeNull("tout a 1 = aucune restriction");
        var badMask = () => svc.UpdateAsync(_old, req with { WeekMask = "0101" });
        await badMask.Should().ThrowAsync<ArgumentException>().WithMessage("*168*");
        var emptyMask = () => svc.UpdateAsync(_old, req with { WeekMask = new string('0', 168) });
        await emptyMask.Should().ThrowAsync<ArgumentException>();
        (await svc.PageAsync(_stationId, new MediaQueryDto(Text: "live"))).Items.Should().ContainSingle(i => i.Id == _old, "le texte de recherche est reconstruit");

        var act = () => svc.UpdateAsync(_old, req with { Title = " " });
        await act.Should().ThrowAsync<ArgumentException>().WithMessage("*titre*");
        var badCat = () => svc.UpdateAsync(_old, req with { CategoryId = 99_999 });
        await badCat.Should().ThrowAsync<ArgumentException>().WithMessage("*Catégorie*");
        var badDates = () => svc.UpdateAsync(_old, req with { StartDate = DateTime.UtcNow, EndDate = DateTime.UtcNow.AddDays(-1) });
        await badDates.Should().ThrowAsync<ArgumentException>().WithMessage("*fin*");
    }

    public void Dispose() => _database.Dispose();
}
