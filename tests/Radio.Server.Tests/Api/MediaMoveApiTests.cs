using System.Net;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>POST S/media/move, POST S/media/move/undo, POST et DELETE S/media/folders (contrat 1.19) sur un vrai Kestrel : roles, audit en une ligne, une seule version de synchronisation.</summary>
public sealed class MediaMoveApiTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-move-api-" + Guid.NewGuid().ToString("N"));
    private int _stationId, _gold, _club;
    private List<long> _ids = new();
    private ApiServer? _api;

    private RadioDbContext Db() => _database.Db();
    private const string S = "/api/stations/RADIO";

    public async Task InitializeAsync()
    {
        Directory.CreateDirectory(_dir);
        using (var db = Db())
        {
            _stationId = Random.Shared.Next(100_000, 900_000);
            db.Stations.Add(new Station { Id = _stationId, Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" });
            var gold = new Category { StationId = _stationId, Code = "GOLD", Name = "Gold", Kind = ItemKind.Music };
            var club = new Category { StationId = _stationId, Code = "CLUB", Name = "Club", Kind = ItemKind.Music };
            db.Categories.AddRange(gold, club);
            await db.SaveChangesAsync();
            (_gold, _club) = (gold.Id, club.Id);
            var items = Enumerable.Range(0, 60).Select(i => new MediaItem
            {
                StationId = _stationId,
                CategoryId = gold.Id,
                Kind = ItemKind.Music,
                Title = $"Titre {i}",
                Artist = "Artiste",
                FilePath = $"/m/{i}.mp3",
                FilePathHash = RadioDbContext.HashPath($"/m/{i}.mp3"),
                DurationMs = 180_000,
                SearchText = "x",
            }).ToList();
            db.MediaItems.AddRange(items);
            await db.SaveChangesAsync();
            _ids = items.Select(i => i.Id).ToList();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var client = new ApiClient(_api!.BaseAddress);
        await client.LoginAsync(user, password, "test");
        return client;
    }

    [Fact]
    public async Task A_programmer_moves_in_one_call_with_one_audit_line_and_one_sync_version()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var version = (await prog.GetAsync<SyncVersionsDto>(S + "/sync")).Versions[SyncDomains.Media];

        var asked = await prog.PostAsync<MediaMoveResultDto>(S + "/media/move", new MediaMoveRequest(_ids, CategoryId: _club));
        asked.Applied.Should().BeFalse("60 elements : le serveur demande confirmation");
        asked.ConfirmQuestion.Should().Contain("60 éléments");
        using (var db = Db()) (await db.Audit.CountAsync(a => a.Action == "media.move")).Should().Be(0, "une question n'ecrit rien");

        var moved = await prog.PostAsync<MediaMoveResultDto>(S + "/media/move", new MediaMoveRequest(_ids, CategoryId: _club, Confirmed: true));
        moved.Moved.Should().Be(60);
        (await prog.GetAsync<SyncVersionsDto>(S + "/sync")).Versions[SyncDomains.Media].Should().Be(version + 1);
        using (var db = Db())
        {
            var line = (await db.Audit.AsNoTracking().Where(a => a.Action == "media.move").ToListAsync()).Should().ContainSingle().Subject;
            line.User.Should().Be("prog");
            line.StationId.Should().Be(_stationId);
            line.Details.Should().Contain("60 déplacés").And.Contain($"catégorie n° {_club}");
        }

        var undone = await prog.PostAsync<MediaMoveResultDto>(S + "/media/move/undo", moved.Undo!);
        undone.Moved.Should().Be(60);
        using (var db = Db())
        {
            (await db.MediaItems.CountAsync(m => m.StationId == _stationId && m.CategoryId == _gold)).Should().Be(60);
            (await db.Audit.CountAsync(a => a.Action == "media.move.undo")).Should().Be(1);
        }
    }

    [Fact]
    public async Task A_host_cannot_move_nor_manage_folders_and_the_refusal_is_written()
    {
        using var host = await LoginAsync("julie", "motdepasse2");
        (await Assert.ThrowsAsync<ApiException>(() => host.PostAsync<MediaMoveResultDto>(S + "/media/move", new MediaMoveRequest(_ids.Take(1).ToList(), CategoryId: _club)))).Status.Should().Be(HttpStatusCode.Forbidden);
        (await Assert.ThrowsAsync<ApiException>(() => host.PostAsync<MediaMoveResultDto>(S + "/media/move/undo", new MediaMoveUndoDto(Array.Empty<MediaMoveUndoGroupDto>(), null, Array.Empty<long>(), null, Array.Empty<long>())))).Status.Should().Be(HttpStatusCode.Forbidden);
        (await Assert.ThrowsAsync<ApiException>(() => host.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("X")))).Status.Should().Be(HttpStatusCode.Forbidden);
        (await Assert.ThrowsAsync<ApiException>(() => host.DeleteAsync<bool>(S + "/media/folders/1"))).Status.Should().Be(HttpStatusCode.Forbidden);
        (await Assert.ThrowsAsync<ApiException>(() => host.PostAsync<VirtualFolderMoveResultDto>(S + "/media/folders/1/move", new VirtualFolderMoveRequest(null)))).Status.Should().Be(HttpStatusCode.Forbidden);
        using var db = Db();
        (await db.MediaItems.CountAsync(m => m.StationId == _stationId && m.CategoryId == _club)).Should().Be(0);
    }

    [Fact]
    public async Task Refusals_come_back_written_and_audited()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var bad = await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<MediaMoveResultDto>(S + "/media/move", new MediaMoveRequest(_ids.Take(1).ToList(), CategoryId: 999_999)));
        bad.Status.Should().Be(HttpStatusCode.BadRequest);
        bad.Message.Should().Contain("Catégorie n° 999999 inconnue");
        using var db = Db();
        (await db.Audit.AsNoTracking().Where(a => a.Action == "media.move").Select(a => a.Success).ToListAsync()).Should().Equal(false);
    }

    [Fact]
    public async Task Secondary_categories_go_through_one_audited_call_and_only_a_poste_that_asks_sees_them_in_a_page()
    {
        // Contrat 1.33 : POST S/media/categories, meme droit que ranger ; GET S/media/page?secondary=true.
        using var prog = await LoginAsync("prog", "motdepasse6");
        var version = (await prog.GetAsync<SyncVersionsDto>(S + "/sync")).Versions[SyncDomains.Media];
        var added = await prog.PostAsync<MediaCategoryMembershipResultDto>(S + "/media/categories", new MediaCategoryMembershipRequest(_ids.Take(3).ToList(), _club));
        added.Changed.Should().Be(3);
        (await prog.GetAsync<SyncVersionsDto>(S + "/sync")).Versions[SyncDomains.Media].Should().Be(version + 1);

        var old = await prog.GetAsync<MediaPageDto>($"{S}/media/page?category={_club}");
        old.Total.Should().Be(0, "sans le parametre, la categorie principale seule : ce que voit un poste plus ancien");
        var page = await prog.GetAsync<MediaPageDto>($"{S}/media/page?category={_club}&secondary=true");
        page.Items.Select(i => i.Id).Should().BeEquivalentTo(_ids.Take(3));
        page.Items.Should().OnlyContain(i => i.CategoryId == _gold && i.SecondaryCategoryIds!.SequenceEqual(new[] { _club }));
        (await prog.GetAsync<MediaItemDto>($"/api/media/{_ids[0]}")).SecondaryCategoryIds.Should().Equal(_club);
        (await prog.GetAsync<MediaTreeDto>(S + "/media/tree")).Nodes.Single(n => n.CategoryId == _club).SecondaryCount.Should().Be(3);

        var removed = await prog.PostAsync<MediaCategoryMembershipResultDto>(S + "/media/categories", new MediaCategoryMembershipRequest(_ids.Take(1).ToList(), _club, Remove: true));
        removed.Changed.Should().Be(1);
        using (var db = Db())
        {
            (await db.Audit.AsNoTracking().Where(a => a.Action == "media.categories").Select(a => a.Details).ToListAsync())
                .Should().SatisfyRespectively(a => a.Should().Contain("3 ajoutés").And.Contain($"catégorie n° {_club}"), r => r.Should().Contain("1 retirés"));
        }
        using var host = await LoginAsync("julie", "motdepasse2");
        (await Assert.ThrowsAsync<ApiException>(() => host.PostAsync<MediaCategoryMembershipResultDto>(S + "/media/categories", new MediaCategoryMembershipRequest(_ids.Take(1).ToList(), _club))))
            .Status.Should().Be(HttpStatusCode.Forbidden);
    }

    [Fact]
    public async Task Folders_are_created_then_receive_items_then_are_deleted()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var folder = await prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("À écouter"));
        folder.Path.Should().Be("/À écouter");
        (await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("À écouter")))).Status.Should().Be(HttpStatusCode.Conflict);

        var moved = await prog.PostAsync<MediaMoveResultDto>(S + "/media/move", new MediaMoveRequest(_ids, FolderId: folder.Id));
        moved.Moved.Should().Be(60, "un dossier qu'aucune horloge ne tire ne se confirme pas");
        (await prog.GetAsync<MediaTreeDto>(S + "/media/tree")).Nodes.Single(n => n.FolderId == folder.Id).Count.Should().Be(60);

        (await prog.DeleteAsync<bool>($"{S}/media/folders/{folder.Id}")).Should().BeTrue();
        (await prog.GetAsync<MediaTreeDto>(S + "/media/tree")).Nodes.Should().NotContain(n => n.FolderId == folder.Id);
        using var db = Db();
        (await db.Audit.AsNoTracking().Where(a => a.Action == "folder.create").Select(a => a.Success).ToListAsync()).Should().Equal(true, false);
        (await db.Audit.CountAsync(a => a.Action == "folder.delete")).Should().Be(1);
    }

    [Fact]
    public async Task A_folder_moves_through_the_api_with_one_audit_line_and_refusals_come_back_written()
    {
        // Contrat 1.36 : POST S/media/folders/{id}/move.
        using var prog = await LoginAsync("prog", "motdepasse6");
        var a = await prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("A"));
        var b = await prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("B"));
        var child = await prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("Enfant", a.Id));
        var version = (await prog.GetAsync<SyncVersionsDto>(S + "/sync")).Versions[SyncDomains.Media];

        var moved = (await prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/{a.Id}/move", new VirtualFolderMoveRequest(b.Id))).Folder!;
        moved.Path.Should().Be("/B/A");
        moved.ParentId.Should().Be(b.Id);
        (await prog.GetAsync<SyncVersionsDto>(S + "/sync")).Versions[SyncDomains.Media].Should().BeGreaterThan(version, "les autres postes relisent l'arbre");
        var tree = await prog.GetAsync<MediaTreeDto>(S + "/media/tree");
        tree.Nodes.Single(n => n.FolderId == a.Id).ParentKey.Should().Be("fol:" + b.Id);
        tree.Nodes.Single(n => n.FolderId == child.Id).ParentKey.Should().Be("fol:" + a.Id);

        var inside = await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/{b.Id}/move", new VirtualFolderMoveRequest(child.Id)));
        inside.Status.Should().Be(HttpStatusCode.Conflict);
        inside.Message.Should().Contain("ne peut pas aller dans lui-même");
        var unknown = await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/999999/move", new VirtualFolderMoveRequest(null)));
        unknown.Status.Should().Be(HttpStatusCode.NotFound);
        unknown.Error.Should().NotBeNull("un dossier inconnu est un 404 ecrit, pas une route absente");
        (await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/{a.Id}/move", new VirtualFolderMoveRequest(999_999)))).Status.Should().Be(HttpStatusCode.BadRequest);

        (await prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/{a.Id}/move", new VirtualFolderMoveRequest(null))).Folder!.Path.Should().Be("/A");
        using var db = Db();
        var audit = await db.Audit.AsNoTracking().Where(x => x.Action == "folder.move").OrderBy(x => x.Id).ToListAsync();
        audit.Select(x => x.Success).Should().Equal(true, false, false, false, true);
        audit[0].Details.Should().Contain("« /A »").And.Contain($"dans le dossier n° {b.Id}").And.Contain("« /B/A »");
        audit[4].Details.Should().Contain("à la racine");
    }

    [Fact]
    public async Task A_move_that_changes_what_a_clock_draws_is_asked_first_and_only_the_confirmed_one_is_audited()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var a = await prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("A"));
        var b = await prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("B"));
        var child = await prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("Enfant", a.Id));
        await prog.PostAsync<MediaMoveResultDto>(S + "/media/move", new MediaMoveRequest(_ids.Take(3).ToList(), FolderId: child.Id));
        using (var db = Db())
        {
            db.Clocks.Add(new Clock { StationId = _stationId, Code = "MATIN", Name = "Matin", Slots = { new ClockSlot { Position = 1, Kind = ClockSlotKind.Pick, Source = new PickSource { VirtualFolderId = a.Id } } } });
            await db.SaveChangesAsync();
        }
        var asked = await prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/{child.Id}/move", new VirtualFolderMoveRequest(b.Id));
        asked.Applied.Should().BeFalse();
        asked.ConfirmDetail.Should().Contain("l'horloge MATIN");
        var done = await prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/{child.Id}/move", new VirtualFolderMoveRequest(b.Id, Confirmed: true));
        done.Folder!.Path.Should().Be("/B/Enfant");
        using var check = Db();
        (await check.Audit.AsNoTracking().CountAsync(x => x.Action == "folder.move")).Should().Be(1, "la question n'ecrit rien et ne s'audite pas");
    }

    [Fact]
    public async Task A_write_refused_by_the_database_is_a_written_409_and_is_audited()
    {
        var refusing = new DbContextOptionsBuilder<RadioDbContext>(_database.Options).AddInterceptors(new Radio.Server.Tests.MediaMoveTests.RefuseFolderWrites()).Options;
        int folder, other;
        using (var db = Db())
        {
            var f = new VirtualFolder { StationId = _stationId, Name = "Été", Path = "/Été" };
            var o = new VirtualFolder { StationId = _stationId, Name = "Autre", Path = "/Autre" };
            db.VirtualFolders.AddRange(f, o);
            await db.SaveChangesAsync();
            (folder, other) = (f.Id, o.Id);
        }
        await using var api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = () => new RadioDbContext(refusing), VoiceTrackRoot = Path.Combine(_dir, "vt2"), ServerVersion = "test" });
        using var prog = new ApiClient(api.BaseAddress);
        await prog.LoginAsync("prog", "motdepasse6", "test");
        var create = await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<VirtualFolderDto>(S + "/media/folders", new VirtualFolderCreateRequest("Ete")));
        create.Status.Should().Be(HttpStatusCode.Conflict);
        create.Error.Should().NotBeNull("un refus ecrit, pas un 500 sans corps");
        var move = await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<VirtualFolderMoveResultDto>($"{S}/media/folders/{folder}/move", new VirtualFolderMoveRequest(other, Confirmed: true)));
        move.Status.Should().Be(HttpStatusCode.Conflict);
        move.Message.Should().Contain("La base a refusé ce dossier");
        using var check = Db();
        (await check.Audit.AsNoTracking().Where(x => x.Action == "folder.create" || x.Action == "folder.move").Select(x => x.Success).ToListAsync())
            .Should().Equal(new[] { false, false }, "les deux refus sont audites");
    }
}
