using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Administration;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Categories secondaires (contrat 1.33, complement ADR-0006 du 2026-11-17) cote mediatheque : ajouter et retirer sans deplacer, refus
/// nommes, une fiche modifiee par un poste plus ancien qui garde ses categories secondaires, un deplacement vers une categorie secondaire qui en fait la
/// principale (et l'annulation qui la rend), l'arbre, les pages, la fiche, la suppression d'une categorie et d'un element.
/// </summary>
public sealed class MediaSecondaryCategoryTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly int _stationId, _otherStation;
    private readonly int _hit, _club, _clubSub, _jingles, _otherCategory;
    private readonly long _a, _b, _c, _jingle, _stream, _orphan;

    public MediaSecondaryCategoryTests()
    {
        using var db = Db();
        db.Database.EnsureCreated();
        _stationId = Random.Shared.Next(100_000, 900_000);
        _otherStation = _stationId + 1;
        db.Stations.AddRange(new Station { Id = _stationId, Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" }, new Station { Id = _otherStation, Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
        db.SaveChanges();
        Category Cat(int station, string code, ItemKind kind, int? parent = null) => new() { StationId = station, Code = code, Name = code, Kind = kind, ParentId = parent };
        var hit = Cat(_stationId, "HIT", ItemKind.Music); var club = Cat(_stationId, "DANSE", ItemKind.Music); var jingles = Cat(_stationId, "JIN", ItemKind.Jingle);
        var other = Cat(_otherStation, "AILLEURS", ItemKind.Music);
        db.Categories.AddRange(hit, club, jingles, other);
        db.SaveChanges();
        var clubSub = Cat(_stationId, "DANSE90", ItemKind.Music, club.Id);
        db.Categories.Add(clubSub);
        db.SaveChanges();
        (_hit, _club, _clubSub, _jingles, _otherCategory) = (hit.Id, club.Id, clubSub.Id, jingles.Id, other.Id);
        var a = Item("a", _hit); var b = Item("b", _hit); var c = Item("c", _club);
        var jingle = Item("j", _jingles, ItemKind.Jingle); var stream = Item("s", _hit, ItemKind.Stream); var orphan = Item("o", null);
        db.MediaItems.AddRange(a, b, c, jingle, stream, orphan);
        db.SaveChanges();
        (_a, _b, _c, _jingle, _stream, _orphan) = (a.Id, b.Id, c.Id, jingle.Id, stream.Id, orphan.Id);
    }

    private MediaItem Item(string name, int? category, ItemKind kind = ItemKind.Music) => new()
    {
        StationId = _stationId,
        CategoryId = category,
        Kind = kind,
        Title = "Titre " + name,
        Artist = "Artiste",
        FilePath = $"/m/{name}.mp3",
        FilePathHash = RadioDbContext.HashPath($"/m/{name}.mp3"),
        DurationMs = 180_000,
        AutoCueOutMs = 180_000,
        SearchText = name,
    };

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => _database.Db();
    private MediaLibraryService Library() => new(Db);

    private async Task<List<int>> SecondaryAsync(long id)
    {
        using var db = Db();
        return await db.MediaItemCategories.AsNoTracking().Where(s => s.MediaItemId == id).OrderBy(s => s.CategoryId).Select(s => s.CategoryId).ToListAsync();
    }

    private async Task<long> MediaVersionAsync()
    {
        using var db = Db();
        return (await SyncVersionStore.ReadAsync(db, _stationId))[SyncDomains.Media];
    }

    private Task<MediaCategoryMembershipResultDto> AddAsync(int category, params long[] ids) => Library().SetSecondaryCategoryAsync(_stationId, new MediaCategoryMembershipRequest(ids, category));
    private Task<MediaCategoryMembershipResultDto> RemoveAsync(int category, params long[] ids) => Library().SetSecondaryCategoryAsync(_stationId, new MediaCategoryMembershipRequest(ids, category, Remove: true));

    [Fact]
    public async Task Adding_to_a_category_keeps_the_primary_category_and_counts_what_was_already_there()
    {
        long before = await MediaVersionAsync();
        var r = await AddAsync(_club, _a, _b);
        r.Changed.Should().Be(2);
        r.Refused.Should().BeEmpty();
        (await SecondaryAsync(_a)).Should().Equal(_club);
        using (var db = Db()) (await db.MediaItems.AsNoTracking().FirstAsync(m => m.Id == _a)).CategoryId.Should().Be(_hit, "le titre n'est pas deplace");
        (await MediaVersionAsync()).Should().Be(before + 1, "un seul changement de mediatheque pour les postes");

        var again = await AddAsync(_club, _a, 999_999_999);
        again.Changed.Should().Be(0);
        again.Unchanged.Should().Be(1);
        again.Ignored.Should().Be(1, "un identifiant inconnu de la station est ignore");
    }

    [Fact]
    public async Task Refusals_name_the_reason_and_write_nothing_for_those_items()
    {
        var r = await AddAsync(_club, _c, _jingle, _stream, _orphan, _a);
        r.Changed.Should().Be(1, "seul le titre de musique d'une autre categorie entre");
        r.Refused.Should().HaveCount(4);
        r.Refused.Single(x => x.Id == _c).Reason.Should().Be(MediaCategoryRules.RefusedAlreadyPrimary);
        r.Refused.Single(x => x.Id == _jingle).Reason.Should().Be(MediaCategoryRules.RefusedKind, "un jingle n'entre pas dans une categorie de musique");
        r.Refused.Single(x => x.Id == _stream).Reason.Should().Be(MediaCategoryRules.RefusedKind, "un flux n'entre dans aucune categorie secondaire");
        r.Refused.Single(x => x.Id == _orphan).Reason.Should().Be(MediaCategoryRules.RefusedNoPrimary);
        r.Refused.Single(x => x.Id == _c).Label.Should().Be("Artiste — Titre c");
        (await SecondaryAsync(_jingle)).Should().BeEmpty();
        (await SecondaryAsync(_stream)).Should().BeEmpty();

        var primary = await RemoveAsync(_hit, _a);
        primary.Changed.Should().Be(0);
        primary.Refused.Single().Reason.Should().Be(MediaCategoryRules.RefusedPrimary, "on ne retire pas un titre de sa categorie principale : on le deplace");

        var act = () => AddAsync(_otherCategory, _a);
        await act.Should().ThrowAsync<ArgumentException>().WithMessage("*inconnue pour cette station*");
    }

    [Fact]
    public async Task Removing_takes_the_item_out_of_the_secondary_category_only()
    {
        await AddAsync(_club, _a, _b);
        var r = await RemoveAsync(_club, _a, _c);
        r.Changed.Should().Be(1);
        r.Refused.Should().ContainSingle(x => x.Id == _c, "DANSE est la categorie principale de c");
        (await SecondaryAsync(_a)).Should().BeEmpty();
        (await SecondaryAsync(_b)).Should().Equal(_club);
        (await RemoveAsync(_club, _a)).Unchanged.Should().Be(1, "deja dehors");
    }

    [Fact]
    public async Task A_put_from_an_older_poste_never_erases_secondary_categories()
    {
        await AddAsync(_club, _a);
        var detail = (await Library().DetailAsync(_a))!;
        detail.SecondaryCategoryIds.Should().Equal(_club);
        // Un poste 1.30 renvoie la fiche telle qu'il la connait : sans le champ (il n'existe pas dans sa demande).
        var put = new MediaUpdateRequest("Nouveau titre", detail.Artist, detail.Album, detail.AlbumArtist, detail.Year, detail.Genre, detail.Label, detail.Publisher, detail.Author,
            detail.Composer, detail.Isrc, detail.Language, detail.Bpm, detail.Mood, detail.Energy, detail.Comment, detail.Kind, detail.CategoryId, detail.IsEnabled, detail.StartDate,
            detail.EndDate, detail.DaypartHoursMask, detail.DaypartDaysMask, detail.GainOverrideDb, detail.WeekMask);
        var after = await Library().UpdateAsync(_a, put);
        after.Title.Should().Be("Nouveau titre");
        after.SecondaryCategoryIds.Should().Equal(_club);
        (await SecondaryAsync(_a)).Should().Equal(_club);

        // La categorie secondaire qui devient principale par la fiche en sort : jamais les deux a la fois.
        var promoted = await Library().UpdateAsync(_a, put with { CategoryId = _club });
        promoted.CategoryId.Should().Be(_club);
        promoted.SecondaryCategoryIds.Should().BeEmpty();
        (await SecondaryAsync(_a)).Should().BeEmpty();
    }

    [Fact]
    public async Task Moving_into_a_secondary_category_makes_it_primary_and_undo_gives_it_back()
    {
        await AddAsync(_club, _a);
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _b }, CategoryId: _club));
        r.Moved.Should().Be(2);
        (await SecondaryAsync(_a)).Should().BeEmpty("devenue principale");
        r.Undo!.SecondaryCategoryId.Should().Be(_club);
        r.Undo.WasSecondary.Should().Equal(_a);

        await Library().UndoMoveAsync(_stationId, r.Undo);
        using (var db = Db()) (await db.MediaItems.AsNoTracking().Where(m => m.Id == _a || m.Id == _b).Select(m => m.CategoryId).ToListAsync()).Should().OnlyContain(c => c == _hit);
        (await SecondaryAsync(_a)).Should().Equal(_club);
        (await SecondaryAsync(_b)).Should().BeEmpty("b n'etait pas dans DANSE avant le deplacement");

        // Une annulation venue d'un poste plus ancien (sans les deux champs) remet les categories principales et rien d'autre.
        var again = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _club));
        await Library().UndoMoveAsync(_stationId, again.Undo! with { SecondaryCategoryId = null, WasSecondary = null });
        (await SecondaryAsync(_a)).Should().BeEmpty();
    }

    [Fact]
    public async Task Tree_pages_and_detail_show_the_secondary_categories_only_to_a_poste_that_asks()
    {
        await AddAsync(_clubSub, _a);
        await AddAsync(_club, _b);
        var tree = await Library().TreeAsync(_stationId);
        var club = tree.Nodes.Single(n => n.CategoryId == _club);
        club.Count.Should().Be(1, "le compteur principal ne change pas");
        club.SecondaryCount.Should().Be(2, "a par la sous-categorie, b directement");
        tree.Nodes.Single(n => n.CategoryId == _clubSub).SecondaryCount.Should().Be(1);
        tree.Nodes.Single(n => n.CategoryId == _hit).SecondaryCount.Should().Be(0);

        var old = await Library().PageAsync(_stationId, new MediaQueryDto(CategoryId: _club));
        old.Items.Select(i => i.Id).Should().Equal(new[] { _c }, "un poste plus ancien ne demande pas les secondaires : la categorie principale seule");
        var page = await Library().PageAsync(_stationId, new MediaQueryDto(CategoryId: _club, IncludeSecondary: true));
        page.Total.Should().Be(3);
        page.Items.Select(i => i.Id).Should().BeEquivalentTo(new[] { _a, _b, _c });
        page.Items.Single(i => i.Id == _a).SecondaryCategoryIds.Should().Equal(_clubSub);
        page.Items.Single(i => i.Id == _a).CategoryId.Should().Be(_hit);
        page.Items.Single(i => i.Id == _c).SecondaryCategoryIds.Should().BeEmpty();
        (await Library().PageAsync(_stationId, new MediaQueryDto(CategoryId: _clubSub, IncludeSecondary: true))).Items.Select(i => i.Id).Should().Equal(_a);

        (await Library().DetailAsync(_a))!.SecondaryCategoryIds.Should().Equal(_clubSub);
    }

    [Fact]
    public async Task A_category_that_holds_secondary_items_cannot_be_deleted_and_a_deleted_item_leaves_no_line()
    {
        await AddAsync(_club, _a);
        var blockers = await new MediaAdminService(Db).CategoryDeleteBlockersAsync(_stationId);
        blockers[_club].Should().Contain(r => r.Contains("en catégorie secondaire"));
        await RemoveAsync(_club, _a);
        await AddAsync(_clubSub, _a);
        var act = () => new MediaAdminService(Db).DeleteCategoryAsync(_stationId, _clubSub);
        await act.Should().ThrowAsync<InvalidOperationException>().WithMessage("*en catégorie secondaire*");

        var deletion = new MediaDeletionService(Db);
        (await deletion.DeleteAsync(_stationId, new MediaDeleteRequest(new[] { _a }, Confirmed: true), "test", "test", "test")).Deleted.Should().ContainSingle();
        (await SecondaryAsync(_a)).Should().BeEmpty();
        (await new MediaAdminService(Db).DeleteCategoryAsync(_stationId, _clubSub)).Should().BeTrue("plus rien ne la retient");
    }

    // ------------------------------------------------------------------ relecture : nature changee, annulation, classement en lot, ajout simultane

    [Fact]
    public async Task Moving_into_jingles_drops_the_music_secondary_categories_and_says_so()
    {
        await AddAsync(_club, _a);
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _jingles));
        r.KindChanged.Should().Be(1);
        r.SecondaryRemoved.Should().Be(1, "un jingle ne reste pas dans une categorie de musique : une source « Danse » le tirerait");
        (await SecondaryAsync(_a)).Should().BeEmpty();
        using var db = Db();
        (await db.MediaItems.AsNoTracking().SingleAsync(m => m.Id == _a)).Kind.Should().Be(ItemKind.Jingle);
    }

    [Fact]
    public async Task A_sheet_that_changes_the_nature_drops_the_secondary_categories_it_no_longer_admits()
    {
        await AddAsync(_club, _a);
        var d = (await Library().DetailAsync(_a))!;
        var put = new MediaUpdateRequest(d.Title, d.Artist, d.Album, d.AlbumArtist, d.Year, d.Genre, d.Label, d.Publisher, d.Author, d.Composer, d.Isrc, d.Language, d.Bpm, d.Mood,
            d.Energy, d.Comment, ItemKind.Jingle, d.CategoryId, d.IsEnabled, d.StartDate, d.EndDate, d.DaypartHoursMask, d.DaypartDaysMask, d.GainOverrideDb, d.WeekMask);
        var after = await Library().UpdateAsync(_a, put);
        after.SecondaryCategoryIds.Should().BeEmpty("la fiche rendue le montre");
        (await SecondaryAsync(_a)).Should().BeEmpty();
    }

    [Fact]
    public async Task Batch_classification_drops_the_line_that_becomes_primary_and_those_of_another_nature()
    {
        await AddAsync(_club, _a, _b);
        var (moved, kinds, dropped) = await Library().AssignCategoryAsync(_stationId, new[] { _a }, _club, alignKind: true);
        moved.Should().Be(1);
        kinds.Should().Be(0);
        dropped.Should().Be(0);
        (await SecondaryAsync(_a)).Should().BeEmpty("DANSE devenue principale n'est plus secondaire");

        var (_, kinds2, dropped2) = await Library().AssignCategoryAsync(_stationId, new[] { _b }, _jingles, alignKind: true);
        kinds2.Should().Be(1);
        dropped2.Should().Be(1);
        (await SecondaryAsync(_b)).Should().BeEmpty("un jingle ne reste pas dans une categorie de musique");
    }


    [Fact]
    public async Task Undoing_a_move_into_jingles_drops_the_jingle_secondary_added_meanwhile()
    {
        int jin2;
        using (var db = Db())
        {
            var c = new Category { StationId = _stationId, Code = "JIN2", Name = "JIN2", Kind = ItemKind.Jingle };
            db.Categories.Add(c);
            db.SaveChanges();
            jin2 = c.Id;
        }
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _jingles));
        (await AddAsync(jin2, _a)).Changed.Should().Be(1, "devenu jingle, il peut entrer dans une autre categorie de jingles (un autre poste)");
        var undone = await Library().UndoMoveAsync(_stationId, r.Undo!);
        undone.SecondaryRemoved.Should().Be(1, "redevenu musique, il ne reste pas dans une categorie de jingles");
        (await SecondaryAsync(_a)).Should().BeEmpty();
        using (var db = Db()) (await db.MediaItems.AsNoTracking().SingleAsync(m => m.Id == _a)).Kind.Should().Be(ItemKind.Music);
    }
    [Fact]
    public async Task Undo_never_leaves_the_restored_primary_category_also_as_secondary()
    {
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _club));
        await AddAsync(_hit, _a); // un autre poste l'ajoute aussi a HIT pendant qu'il est dans DANSE
        (await SecondaryAsync(_a)).Should().Equal(_hit);
        await Library().UndoMoveAsync(_stationId, r.Undo!);
        using (var db = Db()) (await db.MediaItems.AsNoTracking().SingleAsync(m => m.Id == _a)).CategoryId.Should().Be(_hit);
        (await SecondaryAsync(_a)).Should().BeEmpty("HIT redevenue principale n'est pas aussi secondaire");
    }

    [Fact]
    public async Task Adding_the_same_pair_at_the_same_time_as_another_poste_is_not_an_error()
    {
        var library = Library();
        // L'autre poste ecrit la ligne entre la lecture et l'ecriture de celui-ci.
        library.BeforeSecondaryInsertForTests = (db, ids) => db.Database.ExecuteSqlRawAsync(
            "INSERT INTO \"MediaItemCategories\" (\"MediaItemId\", \"CategoryId\", \"AddedAt\") VALUES ({0}, {1}, {2})", ids[0], _club, DateTime.UtcNow);
        var r = await library.SetSecondaryCategoryAsync(_stationId, new MediaCategoryMembershipRequest(new[] { _a, _b }, _club));
        r.Changed.Should().Be(1, "la ligne de a existait deja : ce n'est pas cette demande qui l'a ajoutee");
        r.Unchanged.Should().Be(1);
        r.ChangedIds.Should().Equal(new[] { _b }, "une annulation ne retire que ce que cette demande a ajoute");
        (await SecondaryAsync(_a)).Should().Equal(_club);
        (await SecondaryAsync(_b)).Should().Equal(new[] { _club }, "l'autre element de la demande est bien ajoute");
    }

    [Fact]
    public async Task The_result_names_exactly_the_items_added_so_a_poste_undoes_only_those()
    {
        await AddAsync(_club, _a);
        var r = await AddAsync(_club, _a, _b, _c);
        r.ChangedIds.Should().Equal(_b);
    }

    [Fact]
    public async Task A_title_in_two_sub_categories_of_the_same_family_counts_once()
    {
        await AddAsync(_club, _a);
        await AddAsync(_clubSub, _a);
        await AddAsync(_clubSub, _b);
        var tree = await Library().TreeAsync(_stationId);
        tree.Nodes.Single(n => n.CategoryId == _club).SecondaryCount.Should().Be(2, "a une fois malgre ses deux lignes, b par la sous-categorie");
        tree.Nodes.Single(n => n.CategoryId == _clubSub).SecondaryCount.Should().Be(2);
    }

    [Theory]
    [InlineData(ItemKind.Music, ItemKind.Music, true)]
    [InlineData(ItemKind.Music, ItemKind.Jingle, false)]
    [InlineData(ItemKind.Jingle, ItemKind.Sweeper, true)]
    [InlineData(ItemKind.Jingle, ItemKind.Music, false)]
    [InlineData(ItemKind.Ad, ItemKind.Ad, true)]
    [InlineData(ItemKind.Music, ItemKind.Other, false)]
    [InlineData(ItemKind.Stream, ItemKind.Music, false)]
    [InlineData(ItemKind.Voicetrack, ItemKind.Music, false)]
    [InlineData(ItemKind.Command, ItemKind.Command, false)]
    public void Only_items_of_a_matching_nature_can_also_belong(ItemKind item, ItemKind category, bool expected)
        => MediaCategoryRules.CanAlsoBelong(item, category).Should().Be(expected);

    [Fact]
    public void Sqlite_complement_creates_the_same_table_as_a_new_database()
    {
        static string Flat(string sql) => Regex.Replace(sql, @"\s+", " ").Replace("( ", "(").Replace(" )", ")").Trim().TrimEnd(';');
        using var db = Db();
        var created = Regex.Split(db.Database.GenerateCreateScript(), @";\s*\r?\n").Select(Flat).Where(s => s.Contains("\"MediaItemCategories\"", StringComparison.Ordinal)).ToList();
        created.Should().HaveCount(2, "la table et son index");
        RadioDbContext.SqliteCreateMediaItemCategories.Select(s => Flat(s.Replace(" IF NOT EXISTS", ""))).Should().Equal(created);
    }

    [Fact]
    public async Task An_existing_sqlite_database_receives_the_table()
    {
        using (var db = Db()) await db.Database.ExecuteSqlRawAsync("DROP TABLE \"MediaItemCategories\"");
        using (var db = Db()) await db.InitializeSchemaAsync();
        (await AddAsync(_club, _a)).Changed.Should().Be(1);
    }

    [Fact]
    public void Summary_reads_like_a_sentence()
    {
        MediaCategoryRules.Summary(new MediaCategoryMembershipResultDto(1, 0, 0, Array.Empty<MediaCategoryRefusalDto>()), "Danse", false, "A — T").Should().Be("« A — T » ajouté aussi à « Danse »");
        MediaCategoryRules.Summary(new MediaCategoryMembershipResultDto(3, 1, 0, Array.Empty<MediaCategoryRefusalDto>()), "Danse", true, null).Should().Be("3 éléments retirés de « Danse » · 1 n'y était pas");
        MediaCategoryRules.Summary(new MediaCategoryMembershipResultDto(0, 0, 0, new[] { new MediaCategoryRefusalDto(1, "A — T", MediaCategoryRules.RefusedKind) }), "Danse", false, "A — T")
            .Should().Be("Rien n'a été ajouté à « Danse » · « A — T » n'est pas de la même nature que cette catégorie.");
    }
}
