using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Ranger sans toucher aux fichiers (contrat 1.19, complement ADR-0035) : une categorie est unique par element, un dossier virtuel est une appartenance,
/// un seul appel et une seule version de synchronisation, une confirmation seulement quand elle se justifie, un scan qui ne remet rien en place, des
/// heures deja generees qui gardent leurs lignes.
/// </summary>
public sealed class MediaMoveTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly int _stationId, _otherStation;
    private readonly int _gold, _club, _jingles, _flux, _divers, _otherCategory;
    private readonly int _selection, _ete, _otherFolder;
    private readonly long _a, _b, _c, _jingle, _stream;

    public MediaMoveTests()
    {
        using var db = Db();
        db.Database.EnsureCreated();
        // Identifiants propres a ce test : le signal du processus est commun a tous les tests qui tournent en parallele (par station).
        _stationId = Random.Shared.Next(100_000, 900_000);
        _otherStation = _stationId + 1;
        db.Stations.AddRange(new Station { Id = _stationId, Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" }, new Station { Id = _otherStation, Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
        db.SaveChanges();
        Category Cat(int station, string code, ItemKind kind) => new() { StationId = station, Code = code, Name = code, Kind = kind };
        var gold = Cat(_stationId, "Gold", ItemKind.Music); var club = Cat(_stationId, "Club", ItemKind.Music); var jingles = Cat(_stationId, "Jingles", ItemKind.Jingle);
        var flux = Cat(_stationId, "Flux", ItemKind.Stream); var divers = Cat(_stationId, "Divers", ItemKind.Other); var other = Cat(_otherStation, "Ailleurs", ItemKind.Music);
        db.Categories.AddRange(gold, club, jingles, flux, divers, other);
        var selection = new VirtualFolder { StationId = _stationId, Name = "Sélection", Path = "/Sélection" };
        var ete = new VirtualFolder { StationId = _stationId, Name = "Été", Path = "/Été" };
        var otherFolder = new VirtualFolder { StationId = _otherStation, Name = "Ailleurs", Path = "/Ailleurs" };
        db.VirtualFolders.AddRange(selection, ete, otherFolder);
        db.SaveChanges();
        (_gold, _club, _jingles, _flux, _divers, _otherCategory) = (gold.Id, club.Id, jingles.Id, flux.Id, divers.Id, other.Id);
        (_selection, _ete, _otherFolder) = (selection.Id, ete.Id, otherFolder.Id);
        var a = Item("a", _gold); var b = Item("b", _gold); var c = Item("c", _club);
        var jingle = Item("j", _jingles, ItemKind.Jingle); var stream = Item("s", _gold, ItemKind.Stream);
        db.MediaItems.AddRange(a, b, c, jingle, stream);
        db.SaveChanges();
        (_a, _b, _c, _jingle, _stream) = (a.Id, b.Id, c.Id, jingle.Id, stream.Id);
    }

    private MediaItem Item(string name, int? category, ItemKind kind = ItemKind.Music, int? station = null) => new()
    {
        StationId = station ?? _stationId,
        CategoryId = category,
        Kind = kind,
        Title = name,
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

    private async Task<MediaItem> ItemAsync(long id)
    {
        using var db = Db();
        return await db.MediaItems.AsNoTracking().FirstAsync(m => m.Id == id);
    }

    private async Task<List<long>> MembersAsync(int folder)
    {
        using var db = Db();
        return await db.VirtualFolderItems.AsNoTracking().Where(v => v.VirtualFolderId == folder).OrderBy(v => v.MediaItemId).Select(v => v.MediaItemId).ToListAsync();
    }

    private async Task<long> MediaVersionAsync()
    {
        using var db = Db();
        return (await SyncVersionStore.ReadAsync(db, _stationId))[SyncDomains.Media];
    }

    // ------------------------------------------------------------------ categorie

    [Fact]
    public async Task Changing_category_keeps_the_file_and_undo_puts_each_item_back()
    {
        string path = (await ItemAsync(_a)).FilePath;
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _c }, CategoryId: _jingles));
        r.Applied.Should().BeTrue();
        r.Moved.Should().Be(2);
        r.KindChanged.Should().Be(2, "la musique rangee dans l'habillage en prend la nature, comme a l'ajout d'un fichier");
        var a = await ItemAsync(_a);
        a.CategoryId.Should().Be(_jingles);
        a.Kind.Should().Be(ItemKind.Jingle);
        a.FilePath.Should().Be(path, "le classement ne touche jamais au fichier");

        await Library().UndoMoveAsync(_stationId, r.Undo!);
        (await ItemAsync(_a)).CategoryId.Should().Be(_gold, "chacun retrouve sa categorie, meme venu de categories differentes");
        (await ItemAsync(_a)).Kind.Should().Be(ItemKind.Music);
        (await ItemAsync(_c)).CategoryId.Should().Be(_club);
    }

    [Fact]
    public async Task Items_already_in_the_category_are_counted_apart_and_undo_leaves_them_alone()
    {
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _c }, CategoryId: _club));
        r.Moved.Should().Be(1);
        r.Unchanged.Should().Be(1);
        r.Undo!.Categories.SelectMany(g => g.Ids).Should().Equal(new[] { _a });

        var nothing = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _c }, CategoryId: _club));
        nothing.Moved.Should().Be(0);
        nothing.Undo.Should().BeNull("rien a defaire");
    }

    [Theory]
    [InlineData(ItemKind.Music, ItemKind.Jingle, ItemKind.Jingle)]
    [InlineData(ItemKind.Jingle, ItemKind.Music, ItemKind.Music)]
    [InlineData(ItemKind.Id, ItemKind.Jingle, ItemKind.Id)]
    [InlineData(ItemKind.Sweeper, ItemKind.Id, ItemKind.Sweeper)]
    [InlineData(ItemKind.Music, ItemKind.Other, ItemKind.Music)]
    [InlineData(ItemKind.Music, ItemKind.Stream, ItemKind.Music)]
    [InlineData(ItemKind.Music, ItemKind.Command, ItemKind.Music)]
    [InlineData(ItemKind.Music, ItemKind.Voicetrack, ItemKind.Music)]
    [InlineData(ItemKind.Stream, ItemKind.Music, ItemKind.Stream)]
    [InlineData(ItemKind.Command, ItemKind.Music, ItemKind.Command)]
    [InlineData(ItemKind.Voicetrack, ItemKind.Music, ItemKind.Voicetrack)]
    public void Nature_follows_the_category_only_between_comparable_natures(ItemKind current, ItemKind category, ItemKind expected)
        => MediaMoveRules.KindAfterMove(current, category).Should().Be(expected);

    [Fact]
    public async Task A_stream_or_a_category_of_another_nature_never_changes_what_an_item_is()
    {
        (await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _stream }, CategoryId: _club))).KindChanged.Should().Be(0);
        (await ItemAsync(_stream)).Kind.Should().Be(ItemKind.Stream);
        (await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _divers))).KindChanged.Should().Be(0);
        (await ItemAsync(_a)).Kind.Should().Be(ItemKind.Music);
        (await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _b }, CategoryId: _flux))).KindChanged.Should().Be(0, "un fichier de musique ne devient pas un flux");
        (await ItemAsync(_b)).Kind.Should().Be(ItemKind.Music);
    }

    // ------------------------------------------------------------------ dossiers virtuels

    [Fact]
    public async Task From_a_category_an_item_joins_the_folder_and_keeps_its_category()
    {
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _b }, FolderId: _selection));
        r.Moved.Should().Be(2);
        (await MembersAsync(_selection)).Should().Equal(_a, _b);
        (await ItemAsync(_a)).CategoryId.Should().Be(_gold);

        await Library().UndoMoveAsync(_stationId, r.Undo!);
        (await MembersAsync(_selection)).Should().BeEmpty();
    }

    [Fact]
    public async Task Between_folders_the_item_leaves_the_origin_and_undo_only_takes_out_what_came_in()
    {
        await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _b }, FolderId: _selection));
        await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _b }, FolderId: _ete));

        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _b }, FolderId: _ete, FromFolderId: _selection));
        r.Moved.Should().Be(2, "les deux quittent l'origine");
        (await MembersAsync(_selection)).Should().BeEmpty();
        (await MembersAsync(_ete)).Should().Equal(_a, _b);
        r.Undo!.FolderAdded.Should().Equal(new[] { _a }, "b etait deja dans le dossier cible");

        await Library().UndoMoveAsync(_stationId, r.Undo);
        (await MembersAsync(_selection)).Should().Equal(_a, _b);
        (await MembersAsync(_ete)).Should().Equal(new[] { _b }, "b y etait deja avant le deplacement : il y reste");
    }

    [Fact]
    public async Task Taking_items_out_of_a_folder_alone_leaves_them_in_the_library()
    {
        await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _b }, FolderId: _selection));
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, FromFolderId: _selection));
        r.Moved.Should().Be(1);
        (await MembersAsync(_selection)).Should().Equal(new[] { _b });
        (await ItemAsync(_a)).CategoryId.Should().Be(_gold);
    }

    [Fact]
    public async Task Folders_are_created_listed_in_the_tree_and_deleted_without_touching_their_items()
    {
        var admin = new MediaAdminService(Db);
        var created = await admin.CreateFolderAsync(_stationId, "  À écouter  ");
        created.Name.Should().Be("À écouter");
        created.Path.Should().Be("/À écouter");
        (await Assert.ThrowsAsync<InvalidOperationException>(() => admin.CreateFolderAsync(_stationId, "à ÉCOUTER"))).Message.Should().Contain("existe déjà");
        await Assert.ThrowsAsync<ArgumentException>(() => admin.CreateFolderAsync(_stationId, "   "));
        await Assert.ThrowsAsync<ArgumentException>(() => admin.CreateFolderAsync(_stationId, "a/b"));
        await Assert.ThrowsAsync<ArgumentException>(() => admin.CreateFolderAsync(_stationId, "x", _otherFolder));
        (await Library().TreeAsync(_stationId)).Nodes.Should().Contain(n => n.FolderId == created.Id && n.Label == "À écouter");

        await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, FolderId: created.Id));
        (await admin.DeleteFolderAsync(_stationId, created.Id)).Should().BeTrue();
        (await MembersAsync(created.Id)).Should().BeEmpty();
        (await ItemAsync(_a)).IsEnabled.Should().BeTrue("seule l'appartenance part");
        (await admin.DeleteFolderAsync(_stationId, created.Id)).Should().BeFalse("deja supprime");
        (await admin.DeleteFolderAsync(_stationId, _otherFolder)).Should().BeFalse("dossier d'une autre station");
    }

    // ------------------------------------------------------------------ deplacer un dossier (contrat 1.36)

    private async Task<Dictionary<string, int?>> FolderParentsAsync()
    {
        using var db = Db();
        return await db.VirtualFolders.AsNoTracking().Where(f => f.StationId == _stationId).ToDictionaryAsync(f => f.Path, f => f.ParentId);
    }

    [Fact]
    public async Task A_folder_moves_with_its_subfolders_and_items_and_their_paths_follow()
    {
        var admin = new MediaAdminService(Db);
        var rock = await admin.CreateFolderAsync(_stationId, "Rock", _selection);
        var annees = await admin.CreateFolderAsync(_stationId, "Années 80", rock.Id);
        await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, FolderId: annees.Id));

        var moved = (await admin.MoveFolderAsync(_stationId, rock.Id, _ete))!.Folder;
        moved!.ParentId.Should().Be(_ete);
        moved.Path.Should().Be("/Été/Rock");
        var parents = await FolderParentsAsync();
        parents.Should().ContainKey("/Été/Rock").And.ContainKey("/Été/Rock/Années 80", "le sous-dossier suit, son chemin aussi");
        parents.Keys.Should().NotContain(k => k.StartsWith("/Sélection/", StringComparison.Ordinal));
        parents["/Été/Rock/Années 80"].Should().Be(rock.Id, "le sous-dossier garde son parent");
        (await MembersAsync(annees.Id)).Should().Equal(_a);
        (await Library().TreeAsync(_stationId)).Nodes.Single(n => n.FolderId == rock.Id).ParentKey.Should().Be("fol:" + _ete);

        var root = (await admin.MoveFolderAsync(_stationId, rock.Id, null))!.Folder;
        root!.Path.Should().Be("/Rock");
        root.ParentId.Should().BeNull();
        (await FolderParentsAsync()).Should().ContainKey("/Rock/Années 80");
    }

    [Fact]
    public async Task A_folder_does_not_go_into_itself_nor_into_one_of_its_subfolders()
    {
        var admin = new MediaAdminService(Db);
        var rock = await admin.CreateFolderAsync(_stationId, "Rock", _selection);
        var annees = await admin.CreateFolderAsync(_stationId, "Années 80", rock.Id);
        (await Assert.ThrowsAsync<InvalidOperationException>(() => admin.MoveFolderAsync(_stationId, _selection, _selection))).Message.Should().Contain("ne peut pas aller dans lui-même");
        (await Assert.ThrowsAsync<InvalidOperationException>(() => admin.MoveFolderAsync(_stationId, _selection, annees.Id))).Message.Should().Contain("sous-dossiers");
        (await FolderParentsAsync()).Should().ContainKey("/Sélection/Rock/Années 80", "rien n'a bouge");
    }

    [Fact]
    public async Task A_name_already_taken_in_the_destination_is_refused_and_unknown_folders_are_said()
    {
        var admin = new MediaAdminService(Db);
        await admin.CreateFolderAsync(_stationId, "rock", _ete);
        var rock = await admin.CreateFolderAsync(_stationId, "Rock", _selection);
        (await Assert.ThrowsAsync<InvalidOperationException>(() => admin.MoveFolderAsync(_stationId, rock.Id, _ete))).Message.Should().Contain("existe déjà").And.Contain("« Été »");
        (await Assert.ThrowsAsync<ArgumentException>(() => admin.MoveFolderAsync(_stationId, rock.Id, _otherFolder))).Message.Should().Contain("inconnu");
        (await admin.MoveFolderAsync(_stationId, 999_999, null)).Should().BeNull();
        (await admin.MoveFolderAsync(_stationId, _otherFolder, null)).Should().BeNull("dossier d'une autre station");
        var same = (await admin.MoveFolderAsync(_stationId, rock.Id, _selection))!.Folder;
        same!.Path.Should().Be("/Sélection/Rock", "deja a cette place : rien ne change");
    }

    /// <summary>
    /// Relecture independante (bloquant) : deux deplacements croises A→B et B→A, lus en meme temps, faisaient une boucle de parents (les deux
    /// dossiers disparaissaient de l'arbre). La porte fait attendre chaque ecriture que l'autre deplacement soit arrive a la sienne (1,5 s au plus) :
    /// sans verrou, les deux passent ; avec le verrou des dossiers de la station, le second relit apres le premier et est refuse.
    /// </summary>
    [Fact]
    public async Task Two_crossed_moves_at_the_same_time_never_make_a_loop()
    {
        var admin = new MediaAdminService(Db);
        var gate = new MoveGate();
        var gated = new DbContextOptionsBuilder<RadioDbContext>(_database.Options).AddInterceptors(gate).Options;
        var racing = new MediaAdminService(() => new RadioDbContext(gated));

        var ab = Task.Run(() => racing.MoveFolderAsync(_stationId, _selection, _ete, confirmed: true));
        var ba = Task.Run(() => racing.MoveFolderAsync(_stationId, _ete, _selection, confirmed: true));
        var outcomes = new List<string>();
        foreach (var t in new[] { ab, ba })
        {
            try { await t; outcomes.Add("ok"); }
            catch (InvalidOperationException ex) { outcomes.Add("refus : " + ex.Message); }
        }
        outcomes.Count(o => o == "ok").Should().Be(1, "un seul des deux deplacements croises passe");
        outcomes.Should().ContainSingle(o => o.Contains("ne peut pas aller dans lui-même"));
        using var db = Db();
        var folders = await db.VirtualFolders.AsNoTracking().Where(f => f.StationId == _stationId).ToDictionaryAsync(f => f.Id);
        VirtualFolderMoveRules.IsInsideItself(_selection, folders[_selection].ParentId, id => folders.GetValueOrDefault(id)?.ParentId).Should().BeFalse("aucune boucle de parents");
        (folders[_selection].ParentId is null || folders[_ete].ParentId is null).Should().BeTrue("un des deux reste a la racine");
        _ = admin;
    }

    /// <summary>Fait attendre chaque ecriture de dossier que deux soient arrivees (1,5 s au plus).</summary>
    private sealed class MoveGate : Microsoft.EntityFrameworkCore.Diagnostics.SaveChangesInterceptor
    {
        private int _arrived;
        private readonly TaskCompletionSource _both = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public override async ValueTask<Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int>> SavingChangesAsync(
            Microsoft.EntityFrameworkCore.Diagnostics.DbContextEventData eventData, Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int> result, CancellationToken ct = default)
        {
            if (eventData.Context!.ChangeTracker.Entries<VirtualFolder>().Any(e => e.State == EntityState.Modified))
            {
                if (Interlocked.Increment(ref _arrived) >= 2) _both.TrySetResult();
                await Task.WhenAny(_both.Task, Task.Delay(1500, ct));
            }
            return result;
        }
    }

    [Fact]
    public async Task The_subtree_follows_parent_links_and_a_stale_path_is_repaired()
    {
        var admin = new MediaAdminService(Db);
        var rock = await admin.CreateFolderAsync(_stationId, "Rock", _selection);
        int stale;
        using (var db = Db())
        {
            // Cree pendant un deplacement de « Sélection » sous l'ancien chemin : son parent est bon, son chemin perime.
            var x = new VirtualFolder { StationId = _stationId, ParentId = rock.Id, Name = "X", Path = "/Ailleurs/Rock/X" };
            db.VirtualFolders.Add(x);
            await db.SaveChangesAsync();
            stale = x.Id;
        }
        (await admin.MoveFolderAsync(_stationId, rock.Id, _ete))!.Folder!.Path.Should().Be("/Été/Rock");
        using (var db = Db())
            (await db.VirtualFolders.AsNoTracking().SingleAsync(f => f.Id == stale)).Path.Should().Be("/Été/Rock/X", "le sous-arbre se suit par ParentId, et son chemin est recalcule");
        (await admin.CreateFolderAsync(_stationId, "X", _selection)).Path.Should().Be("/Sélection/X", "plus de chemin fantome qui refuse a tort");
    }

    [Fact]
    public async Task Moving_a_folder_out_of_or_into_a_folder_a_clock_draws_from_asks_first()
    {
        var admin = new MediaAdminService(Db);
        var rock = await admin.CreateFolderAsync(_stationId, "Rock", _selection);
        await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, _b }, FolderId: rock.Id));
        using (var db = Db())
        {
            db.Clocks.Add(new Clock { StationId = _stationId, Code = "MATIN", Name = "Matin", Slots = { new ClockSlot { Position = 1, Kind = ClockSlotKind.Pick, Source = new PickSource { VirtualFolderId = _selection } } } });
            db.MusicTemplates.Add(new MusicTemplate { StationId = _stationId, Code = "SOIR", Name = "Soir", Slots = { new MusicTemplateSlot { Position = 1, Source = new PickSource { VirtualFolderId = _ete } } } });
            await db.SaveChangesAsync();
        }
        var asked = await admin.MoveFolderAsync(_stationId, rock.Id, _ete);
        asked!.Applied.Should().BeFalse("une horloge tire dans l'ancien dossier, une sequence dans le nouveau");
        asked.ConfirmQuestion.Should().Be("Déplacer le dossier « Rock » dans « Été » ?");
        asked.ConfirmDetail.Should().Contain("l'horloge MATIN").And.Contain("la séquence SOIR").And.Contain("ses 2 éléments quittent « Sélection » et entrent dans « Été »");
        using (var db = Db()) (await db.VirtualFolders.AsNoTracking().SingleAsync(f => f.Id == rock.Id)).ParentId.Should().Be(_selection, "rien n'est ecrit avant la confirmation");

        (await admin.MoveFolderAsync(_stationId, rock.Id, _ete, confirmed: true))!.Applied.Should().BeTrue();
        // Entre deux freres sous « Été » (que tire SOIR) : l'ancetre commun garde son sous-arbre, rien ne change pour SOIR, pas de question.
        var soeur = await admin.CreateFolderAsync(_stationId, "Sœur", _ete);
        (await admin.MoveFolderAsync(_stationId, rock.Id, soeur.Id))!.Applied.Should().BeTrue("un deplacement sous le meme ancetre tire ne change rien a ce qu'il tire");
        var empty = await admin.CreateFolderAsync(_stationId, "Vide", _selection);
        (await admin.MoveFolderAsync(_stationId, empty.Id, _ete))!.Applied.Should().BeTrue("un dossier sans element ne change rien a ce qui est tire");
    }

    [Fact]
    public async Task A_write_refused_by_the_database_becomes_a_written_refusal()
    {
        var refusing = new DbContextOptionsBuilder<RadioDbContext>(_database.Options).AddInterceptors(new RefuseFolderWrites()).Options;
        var admin = new MediaAdminService(() => new RadioDbContext(refusing));
        (await Assert.ThrowsAsync<InvalidOperationException>(() => admin.CreateFolderAsync(_stationId, "Ete"))).Message.Should().Be(MediaAdminService.FolderWriteRefused);
        (await Assert.ThrowsAsync<InvalidOperationException>(() => admin.MoveFolderAsync(_stationId, _ete, _selection, confirmed: true))).Message.Should().Be(MediaAdminService.FolderWriteRefused);
    }

    /// <summary>Joue la base qui refuse l'ecriture d'un dossier (index unique selon sa collation, cle etrangere).</summary>
    internal sealed class RefuseFolderWrites : Microsoft.EntityFrameworkCore.Diagnostics.SaveChangesInterceptor
    {
        public override ValueTask<Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int>> SavingChangesAsync(
            Microsoft.EntityFrameworkCore.Diagnostics.DbContextEventData eventData, Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int> result, CancellationToken ct = default)
            => eventData.Context!.ChangeTracker.Entries<VirtualFolder>().Any(e => e.State is EntityState.Added or EntityState.Modified)
                ? throw new DbUpdateException("Duplicate entry for key 'IX_VirtualFolders_StationId_Path'")
                : ValueTask.FromResult(result);
    }

    [Fact]
    public void The_shared_rule_finds_a_destination_inside_the_folder()
    {
        var parents = new Dictionary<int, int?> { [1] = null, [2] = 1, [3] = 2, [4] = null };
        VirtualFolderMoveRules.IsInsideItself(1, 3, id => parents.GetValueOrDefault(id)).Should().BeTrue();
        VirtualFolderMoveRules.IsInsideItself(1, 1, id => parents.GetValueOrDefault(id)).Should().BeTrue();
        VirtualFolderMoveRules.IsInsideItself(2, 4, id => parents.GetValueOrDefault(id)).Should().BeFalse();
        VirtualFolderMoveRules.IsInsideItself(2, null, id => parents.GetValueOrDefault(id)).Should().BeFalse();
        var loop = new Dictionary<int, int?> { [5] = 6, [6] = 5 };
        VirtualFolderMoveRules.IsInsideItself(1, 5, id => loop.GetValueOrDefault(id)).Should().BeFalse("une boucle en base n'arrete pas le serveur");
    }

    [Fact]
    public async Task A_folder_used_by_a_clock_is_not_deleted()
    {
        using (var db = Db())
        {
            db.Clocks.Add(new Clock { StationId = _stationId, Code = "MATIN", Name = "Matin", Slots = { new ClockSlot { Position = 1, Kind = ClockSlotKind.Pick, Source = new PickSource { VirtualFolderId = _selection } } } });
            await db.SaveChangesAsync();
        }
        (await Assert.ThrowsAsync<InvalidOperationException>(() => new MediaAdminService(Db).DeleteFolderAsync(_stationId, _selection))).Message.Should().Contain("MATIN");
    }

    // ------------------------------------------------------------------ une station, une demande

    [Fact]
    public async Task Another_station_is_never_touched()
    {
        long foreign;
        using (var db = Db())
        {
            var other = Item("ailleurs", _otherCategory, station: _otherStation);
            db.MediaItems.Add(other);
            await db.SaveChangesAsync();
            foreign = other.Id;
        }
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a, foreign }, CategoryId: _club));
        r.Moved.Should().Be(1);
        r.Ignored.Should().Be(1);
        (await ItemAsync(foreign)).CategoryId.Should().Be(_otherCategory);

        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _otherCategory)));
        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, FolderId: _otherFolder)));
        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, FromFolderId: _otherFolder)));

        var undo = new MediaMoveUndoDto(new[] { new MediaMoveUndoGroupDto(_gold, ItemKind.Music, new[] { foreign }) }, null, Array.Empty<long>(), null, Array.Empty<long>());
        await Library().UndoMoveAsync(_stationId, undo);
        (await ItemAsync(foreign)).CategoryId.Should().Be(_otherCategory, "une annulation forgee ne touche pas une autre station");
    }

    [Fact]
    public async Task An_empty_or_aimless_request_is_refused()
    {
        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(Array.Empty<long>(), CategoryId: _club)));
        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a })));
        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, FolderId: _ete, FromFolderId: _ete)));
        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(Enumerable.Range(1, MediaMoveRules.MaxItems + 1).Select(i => (long)i).ToList(), CategoryId: _club)));
    }

    // ------------------------------------------------------------------ un seul increment, une seule transaction

    private async Task<List<long>> SeedAsync(int count, int category)
    {
        using var db = Db();
        var items = Enumerable.Range(0, count).Select(i => Item("lot-" + Guid.NewGuid().ToString("N"), category)).ToList();
        db.MediaItems.AddRange(items);
        await db.SaveChangesAsync();
        return items.Select(i => i.Id).ToList();
    }

    [Fact]
    public async Task Moving_500_items_takes_one_call_and_one_sync_version()
    {
        var ids = await SeedAsync(500, _gold);
        long before = await MediaVersionAsync();
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, CategoryId: _club, Confirmed: true));
        r.Moved.Should().Be(500);
        (await MediaVersionAsync()).Should().Be(before + 1);
        using (var db = Db()) (await db.MediaItems.CountAsync(m => ids.Contains(m.Id) && m.CategoryId == _club)).Should().Be(500);

        before = await MediaVersionAsync();
        await Library().UndoMoveAsync(_stationId, r.Undo!);
        (await MediaVersionAsync()).Should().Be(before + 1);

        before = await MediaVersionAsync();
        var folder = await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, FolderId: _ete));
        folder.Moved.Should().Be(500);
        (await MediaVersionAsync()).Should().Be(before + 1, "l'appartenance aussi : une seule version pour les 500 lignes");
        before = await MediaVersionAsync();
        await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, FolderId: _selection, FromFolderId: _ete));
        (await MediaVersionAsync()).Should().Be(before + 1);
    }

    [Fact]
    public async Task Nothing_changed_means_no_sync_version()
    {
        long before = await MediaVersionAsync();
        await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _c }, CategoryId: _club));
        (await MediaVersionAsync()).Should().Be(before);
    }

    [Fact]
    public async Task A_refused_folder_leaves_the_category_as_it_was()
    {
        // Refus avant la transaction : ni categorie ni dossier ne changent.
        await Assert.ThrowsAsync<ArgumentException>(() => Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _club, FolderId: _otherFolder)));
        (await ItemAsync(_a)).CategoryId.Should().Be(_gold);
    }

    // ------------------------------------------------------------------ confirmation seulement quand elle se justifie

    private async Task ClockOnAsync(int category, string code = "MATIN")
    {
        using var db = Db();
        db.Clocks.Add(new Clock { StationId = _stationId, Code = code, Name = code, Slots = { new ClockSlot { Position = 1, Kind = ClockSlotKind.Pick, Source = new PickSource { CategoryId = category } } } });
        await db.SaveChangesAsync();
    }

    [Fact]
    public async Task A_common_gesture_asks_nothing_even_between_categories_a_clock_draws_from()
    {
        await ClockOnAsync(_gold);
        await ClockOnAsync(_club, "SOIR");
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _a }, CategoryId: _club));
        r.Applied.Should().BeTrue("Gold garde de quoi tirer");
        (await ItemAsync(_a)).CategoryId.Should().Be(_club);
    }

    [Fact]
    public async Task Emptying_a_category_a_clock_draws_from_asks_first_and_writes_nothing()
    {
        await ClockOnAsync(_club);
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _c }, CategoryId: _gold));
        r.Applied.Should().BeFalse();
        r.Moved.Should().Be(0);
        r.ConfirmQuestion.Should().Be("Déplacer cet élément vers « Gold » ?");
        r.ConfirmDetail.Should().Contain("« Club »").And.Contain("l'horloge MATIN").And.Contain("heures déjà générées");
        (await ItemAsync(_c)).CategoryId.Should().Be(_club, "rien n'est ecrit avant la reponse");

        (await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _c }, CategoryId: _gold, Confirmed: true))).Moved.Should().Be(1);
        (await ItemAsync(_c)).CategoryId.Should().Be(_gold);
    }

    [Fact]
    public async Task A_sequence_counts_as_much_as_a_clock_and_a_parent_source_includes_its_children()
    {
        int family;
        using (var db = Db())
        {
            var parent = new Category { StationId = _stationId, Code = "Famille", Name = "Famille", Kind = ItemKind.Music };
            db.Categories.Add(parent);
            await db.SaveChangesAsync();
            family = parent.Id;
            (await db.Categories.FirstAsync(c => c.Id == _club)).ParentId = family;
            db.MusicTemplates.Add(new MusicTemplate { StationId = _stationId, Code = "STD", Name = "Standard", Slots = { new MusicTemplateSlot { Position = 1, Source = new PickSource { CategoryId = family } } } });
            await db.SaveChangesAsync();
        }
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { _c }, CategoryId: _gold));
        r.Applied.Should().BeFalse("la sequence tire dans la famille, et Club en etait le dernier element");
        r.ConfirmDetail.Should().Contain("« Famille »").And.Contain("la séquence STD");
    }

    [Fact]
    public async Task Fifty_items_ask_first_but_only_when_the_rotation_is_touched()
    {
        var ids = await SeedAsync(MediaMoveRules.ConfirmThreshold, _gold);
        var r = await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, CategoryId: _club));
        r.Applied.Should().BeFalse();
        r.ConfirmQuestion.Should().Contain($"{MediaMoveRules.ConfirmThreshold} éléments").And.Contain("« Club »");
        r.ConfirmDetail.Should().Contain("ne bougent pas sur le disque");
        using (var db = Db()) (await db.MediaItems.CountAsync(m => m.CategoryId == _club)).Should().Be(1, "seul c y est");

        var below = await SeedAsync(MediaMoveRules.ConfirmThreshold - 1, _gold);
        (await Library().MoveAsync(_stationId, new MediaMoveRequest(below, CategoryId: _club))).Applied.Should().BeTrue();

        (await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, FolderId: _selection))).Applied.Should().BeTrue("aucune horloge ne tire dans ce dossier");
    }

    [Fact]
    public async Task A_folder_a_clock_draws_from_asks_like_a_category()
    {
        using (var db = Db())
        {
            db.Clocks.Add(new Clock { StationId = _stationId, Code = "NUIT", Name = "Nuit", Slots = { new ClockSlot { Position = 1, Kind = ClockSlotKind.Pick, Source = new PickSource { VirtualFolderId = _selection } } } });
            await db.SaveChangesAsync();
        }
        var ids = await SeedAsync(MediaMoveRules.ConfirmThreshold, _gold);
        (await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, FolderId: _selection))).Applied.Should().BeFalse("la rotation est touchee");
        (await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, FolderId: _selection, Confirmed: true))).Moved.Should().Be(MediaMoveRules.ConfirmThreshold);

        var last = await Library().MoveAsync(_stationId, new MediaMoveRequest(ids, FromFolderId: _selection));
        last.Applied.Should().BeFalse("le dossier n'aurait plus rien a tirer");
        last.ConfirmDetail.Should().Contain("« Sélection »").And.Contain("l'horloge NUIT");
    }

    // ------------------------------------------------------------------ le scan et la rotation

    [Fact]
    public async Task A_new_scan_does_not_put_a_moved_item_back()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-move-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string file = Path.Combine(dir, "Artiste - Titre.wav");
            TestAudio.WriteWav(file, seconds: 1, amplitude: 0.2f);
            int rootId;
            using (var db = Db())
            {
                var row = new ScanRoot { StationId = _stationId, Path = dir, Recursive = true, DefaultKind = ItemKind.Music, DefaultCategoryId = _gold };
                db.ScanRoots.Add(row);
                await db.SaveChangesAsync();
                rootId = row.Id;
            }
            ScanRoot root;
            using (var db = Db()) root = await db.ScanRoots.AsNoTracking().FirstAsync(r => r.Id == rootId);
            var scanner = new MediaScanner(Db, null);
            await scanner.ScanAsync(root);
            long id;
            using (var db = Db()) id = await db.MediaItems.Where(m => m.FilePath == file).Select(m => m.Id).FirstAsync();
            (await ItemAsync(id)).CategoryId.Should().Be(_gold, "la racine de scan donne sa categorie a un element nouveau");

            await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { id }, CategoryId: _jingles));
            await Library().MoveAsync(_stationId, new MediaMoveRequest(new[] { id }, FolderId: _selection));

            // Scan sans changement, puis fichier modifie (tags et analyse relus), par le scan complet comme par la surveillance.
            await scanner.ScanAsync(root);
            (await ItemAsync(id)).CategoryId.Should().Be(_jingles);
            TestAudio.WriteWav(file, seconds: 2, amplitude: 0.3f);
            File.SetLastWriteTimeUtc(file, DateTime.UtcNow.AddMinutes(1));
            (await scanner.ScanAsync(root)).Updated.Should().Be(1);
            var item = await ItemAsync(id);
            item.CategoryId.Should().Be(_jingles, "le scan ne fixe la categorie que d'un element nouveau");
            item.Kind.Should().Be(ItemKind.Jingle);
            File.SetLastWriteTimeUtc(file, DateTime.UtcNow.AddMinutes(2));
            await scanner.ScanFileAsync(root, file, analyze: false);
            (await ItemAsync(id)).CategoryId.Should().Be(_jingles);
            (await MembersAsync(_selection)).Should().Equal(new[] { id }, "l'appartenance au dossier non plus");
        }
        finally { try { Directory.Delete(dir, true); } catch (Exception) { } }
    }

    [Fact]
    public async Task Hours_already_generated_keep_their_lines_and_the_next_generation_draws_from_the_new_category()
    {
        var t0 = new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);
        var ids = await SeedAsync(60, _club);
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        using (var db = Db())
        {
            // Une horloge qui tire seulement dans Club, sur toute la grille de la station.
            var clock = new Clock { StationId = _stationId, Code = "CLUB", Name = "Club" };
            for (int i = 0; i < 20; i++) clock.Slots.Add(new ClockSlot { Position = i, Kind = ClockSlotKind.Pick, Source = new PickSource { CategoryId = _club } });
            db.Clocks.Add(clock);
            await db.SaveChangesAsync();
            await db.GridAssignments.Where(g => g.StationId == _stationId).ExecuteUpdateAsync(s => s.SetProperty(g => g.ClockId, clock.Id));
        }
        (await svc.GenerateAsync(_stationId, t0, t0.AddHours(1), new GenerationOptions(Seed: 3))).HoursGenerated.Should().Be(1);
        var planned = (await svc.GetHourAsync(_stationId, t0))!.Entries.Where(e => e.MediaItemId is not null).Select(e => e.MediaItemId!.Value).ToList();
        planned.Should().NotBeEmpty();

        var all = ids.Append(_c).ToList();
        (await Library().MoveAsync(_stationId, new MediaMoveRequest(all, CategoryId: _gold, Confirmed: true))).Moved.Should().Be(all.Count);

        (await svc.GetHourAsync(_stationId, t0))!.Entries.Where(e => e.MediaItemId is not null).Select(e => e.MediaItemId!.Value).Should().Equal(planned, "la generation d'une heure deja planifiee n'est pas modifiee");
        var next = await svc.GenerateAsync(_stationId, t0.AddHours(1), t0.AddHours(2), new GenerationOptions(Seed: 3));
        next.HoursGenerated.Should().Be(1);
        (await svc.GetHourAsync(_stationId, t0.AddHours(1)))!.Entries.Where(e => e.MediaItemId is not null).Should().BeEmpty("Club est vide : la prochaine generation n'y trouve plus rien");
    }
}
