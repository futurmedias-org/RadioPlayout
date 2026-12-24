using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Infrastructure;
using Microsoft.EntityFrameworkCore.Metadata;
using Microsoft.EntityFrameworkCore.Migrations;
using MySqlConnector;
using Radio.Contracts;
using Radio.Server.Data;
using Testcontainers.MariaDb;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Fournit une MariaDB 10.11 de test, dans cet ordre :
///  1. RADIO_TEST_MARIADB (chaine de connexion vers une base jetable existante) ;
///  2. Testcontainers (Docker joignable) ;
///  3. MariaDB portable dans tools/mariadb/win-x64 d'un dossier parent, ou dans RADIO_MARIADB_PORTABLE (poste Windows sans Docker) : instance
///     ephemere sur un port libre, arretee et effacee a la fin ;
///  4. sinon les tests MariaDB sont ignores avec la raison.
/// </summary>
public sealed class MariaDbFixture : IAsyncLifetime
{
    private MariaDbContainer? _container;
    private Process? _local;
    private string? _dataDir;

    public string? ConnectionString { get; private set; }
    public string Reason { get; private set; } = "";
    public bool Available => ConnectionString is not null;
    public string Source { get; private set; } = "";

    public async Task InitializeAsync()
    {
        if (Environment.GetEnvironmentVariable("RADIO_TEST_MARIADB") is { Length: > 0 } env)
        {
            ConnectionString = env; Source = "env"; return;
        }
        try
        {
            _container = new MariaDbBuilder("mariadb:10.11").WithDatabase("radio_test").WithUsername("radio").WithPassword("radio").Build();
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(90));
            await _container.StartAsync(cts.Token);
            ConnectionString = _container.GetConnectionString(); Source = "testcontainers"; return;
        }
        catch (Exception ex)
        {
            Reason = "Docker indisponible (" + ex.GetType().Name + ")";
            _container = null;
        }
        if (OperatingSystem.IsWindows() && await TryStartPortableAsync()) { Source = "portable"; return; }
        Reason += " ; MariaDB portable absente (tools/mariadb/win-x64) ou non demarree";
    }

    private static string? FindPortable()
    {
        // RADIO_MARIADB_PORTABLE : dossier de la MariaDB portable (« …/tools/mariadb » ou son « win-x64 » ou son « bin »), quand elle n'est pas
        // dans un dossier parent des tests (copie de travail a part, worktree).
        if (Environment.GetEnvironmentVariable("RADIO_MARIADB_PORTABLE") is { Length: > 0 } given)
            foreach (string bin in new[] { given, Path.Combine(given, "bin"), Path.Combine(given, "win-x64", "bin") })
                if (File.Exists(Path.Combine(bin, "mariadbd.exe"))) return bin;
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 8 && dir is not null; i++, dir = dir.Parent)
        {
            string bin = Path.Combine(dir.FullName, "tools", "mariadb", "win-x64", "bin");
            if (File.Exists(Path.Combine(bin, "mariadbd.exe"))) return bin;
        }
        return null;
    }

    private async Task<bool> TryStartPortableAsync()
    {
        string? bin = FindPortable();
        if (bin is null) return false;
        try
        {
            _dataDir = Path.Combine(Path.GetTempPath(), "radio-mariadb-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(_dataDir);
            var install = Process.Start(new ProcessStartInfo(Path.Combine(bin, "mariadb-install-db.exe"))
            {
                ArgumentList = { "--datadir=" + _dataDir, "--password=radio" },
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
            })!;
            await install.WaitForExitAsync();
            if (install.ExitCode != 0) { Reason += " ; mariadb-install-db : " + await install.StandardError.ReadToEndAsync(); return false; }

            int port = FreePort();
            _local = Process.Start(new ProcessStartInfo(Path.Combine(bin, "mariadbd.exe"))
            {
                ArgumentList = { "--datadir=" + _dataDir, "--port=" + port, "--bind-address=127.0.0.1", "--console", "--skip-name-resolve",
                    "--innodb-buffer-pool-size=64M", "--innodb-log-file-size=32M", "--innodb-flush-log-at-trx-commit=0", "--skip-log-bin", "--max-connections=50" },
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
            })!;
            _local.BeginOutputReadLine();
            _local.BeginErrorReadLine();

            string admin = $"Server=127.0.0.1;Port={port};User=root;Password=radio;";
            var sw = Stopwatch.StartNew();
            while (sw.Elapsed < TimeSpan.FromSeconds(60))
            {
                if (_local.HasExited) { Reason += " ; mariadbd s'est arrete"; return false; }
                try
                {
                    using var c = new MySqlConnection(admin);
                    await c.OpenAsync();
                    using var cmd = c.CreateCommand();
                    cmd.CommandText = "CREATE DATABASE IF NOT EXISTS radio_test CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci";
                    await cmd.ExecuteNonQueryAsync();
                    ConnectionString = admin + "Database=radio_test;";
                    return true;
                }
                catch (Exception) { await Task.Delay(500); }
            }
            Reason += " ; mariadbd ne repond pas";
            return false;
        }
        catch (Exception ex)
        {
            Reason += " ; " + ex.Message;
            return false;
        }
    }

    private static int FreePort()
    {
        using var l = new TcpListener(IPAddress.Loopback, 0);
        l.Start();
        return ((IPEndPoint)l.LocalEndpoint).Port;
    }

    public async Task DisposeAsync()
    {
        if (_container is not null) await _container.DisposeAsync();
        if (_local is not null)
        {
            try { if (!_local.HasExited) _local.Kill(true); } catch (Exception) { }
            _local.Dispose();
        }
        if (_dataDir is not null) { try { Directory.Delete(_dataDir, true); } catch (Exception) { } }
    }
}

[CollectionDefinition("mariadb")]
public sealed class MariaDbCollection : ICollectionFixture<MariaDbFixture> { }

[Collection("mariadb")]
public sealed class MariaDbTests
{
    private readonly MariaDbFixture _fx;
    public MariaDbTests(MariaDbFixture fx) => _fx = fx;

    private RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!));

    [SkippableFact]
    public async Task Migrations_apply_on_a_fresh_database_and_are_idempotent()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using var db = Db();
        await db.Database.MigrateAsync();
        (await db.Database.GetPendingMigrationsAsync()).Should().BeEmpty();
        await db.Database.MigrateAsync();
        var applied = await db.Database.GetAppliedMigrationsAsync();
        applied.Should().NotBeEmpty();
        db.IsMySql.Should().BeTrue();
    }

    [SkippableFact]
    public async Task Fulltext_search_and_constraints_work_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using var db = Db();
        await db.Database.MigrateAsync();
        var st = new Station { Code = "FT" + Guid.NewGuid().ToString("N")[..6], Name = "Fulltext" };
        db.Stations.Add(st);
        await db.SaveChangesAsync();
        MediaItem Item(string artist, string title, string path) => new()
        {
            StationId = st.Id,
            Artist = artist,
            Title = title,
            FilePath = path,
            FilePathHash = RadioDbContext.HashPath(path),
            DurationMs = 1000,
            SearchText = RadioDbContext.NormalizeSearchText(artist, title),
        };
        db.MediaItems.AddRange(Item("Angèle", "Bruxelles je t'aime", "/ft/1.flac"), Item("Stromae", "Alors on danse", "/ft/2.flac"), Item("Clara Luciani", "Respire encore", "/ft/3.flac"));
        await db.SaveChangesAsync();

        var hits = await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, "brux ang"));
        hits.Should().ContainSingle().Which.Artist.Should().Be("Angèle");
        (await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, "stromae danse"))).Should().ContainSingle();
        (await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, "stromae luciani"))).Should().BeEmpty();

        db.MediaItems.Add(Item("dup", "dup", "/ft/1.flac"));
        var act = () => db.SaveChangesAsync();
        await act.Should().ThrowAsync<DbUpdateException>("chemin unique par station");
        db.ChangeTracker.Clear();

        db.Stations.Remove(await db.Stations.FirstAsync(s => s.Id == st.Id));
        await db.SaveChangesAsync();
        (await db.MediaItems.CountAsync(m => m.StationId == st.Id)).Should().Be(0, "cascade");
    }

    /// <summary>
    /// Migration LogHourFree (heure libre) : une image plus ancienne (flux de secours, retour arriere) cree une heure sans connaitre la
    /// colonne, elle vaut faux ; le drapeau s'ecrit et se relit, et repasse a faux.
    /// </summary>
    [SkippableFact]
    public async Task The_free_hour_column_defaults_to_false_for_an_older_image_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using var db = Db();
        await db.Database.MigrateAsync();
        var st = new Station { Code = "FH" + Guid.NewGuid().ToString("N")[..6], Name = "Heure libre" };
        db.Stations.Add(st);
        await db.SaveChangesAsync();
        var hour = new DateTime(2026, 11, 11, 19, 0, 0, DateTimeKind.Utc);
        await db.Database.ExecuteSqlInterpolatedAsync(
            $"INSERT INTO LogHours (StationId, HourStartUtc, GeneratedAtUtc, PlannedMs, DeltaMs, ScreensMs, State, ConflictsJson, LogListId, IsManuallyEdited, Version) VALUES ({st.Id}, {hour}, {hour}, 0, 0, 0, 0, '[]', 0, 0, 1)");
        var row = await db.LogHours.SingleAsync(h => h.StationId == st.Id);
        row.IsFree.Should().BeFalse("defaut 0 en base");
        row.IsFree = true;
        db.LogHours.Add(new LogHourRow { StationId = st.Id, HourStartUtc = hour.AddHours(1), IsFree = true });
        db.LogHours.Add(new LogHourRow { StationId = st.Id, HourStartUtc = hour.AddHours(2) });
        await db.SaveChangesAsync();
        using (var check = Db())
            (await check.LogHours.Where(h => h.StationId == st.Id).OrderBy(h => h.HourStartUtc).Select(h => h.IsFree).ToListAsync()).Should().Equal(true, true, false);
        row.IsFree = false;
        await db.SaveChangesAsync();
        using (var check = Db()) (await check.LogHours.SingleAsync(h => h.StationId == st.Id && h.HourStartUtc == hour)).IsFree.Should().BeFalse();
        db.Stations.Remove(st);
        await db.SaveChangesAsync();
    }

    /// <summary>La meme faute que sur SQLite : deux stations numerotent leurs lignes depuis 1, chacune ecrit les siennes. Un refus de la base est reconnu tel quel.</summary>
    [SkippableFact]
    public async Task Two_stations_write_their_playlist_with_the_same_line_numbers_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db())
        {
            await db.Database.MigrateAsync();
            db.Stations.AddRange(new Station { Code = "K1" + Guid.NewGuid().ToString("N")[..6], Name = "Une" }, new Station { Code = "K2" + Guid.NewGuid().ToString("N")[..6], Name = "Deux" });
            await db.SaveChangesAsync();
        }
        int[] ids;
        using (var db = Db()) ids = await db.Stations.AsNoTracking().OrderByDescending(s => s.Id).Take(2).Select(s => s.Id).ToArrayAsync();
        await using var w1 = new Radio.Server.Core.DurableWriter(Db);
        await using var w2 = new Radio.Server.Core.DurableWriter(Db);
        var p1 = await new Radio.Server.Core.PlaylistStore(ids[0], Db, w1).LoadAsync();
        var p2 = await new Radio.Server.Core.PlaylistStore(ids[1], Db, w2).LoadAsync();
        for (int i = 0; i < 7; i++)
        {
            p1.Append(new Radio.Automation.PlaylistEntry { Title = "A" + i, FilePath = "/a", DurationMs = 1000, Cues = new CuePointsDto(0, 1000, null, null, null, null, null, 0) });
            p2.Append(new Radio.Automation.PlaylistEntry { Title = "B" + i, FilePath = "/b", DurationMs = 1000, Cues = new CuePointsDto(0, 1000, null, null, null, null, null, 0) });
        }
        (await w1.FlushAsync(TimeSpan.FromSeconds(20))).Should().BeTrue();
        (await w2.FlushAsync(TimeSpan.FromSeconds(20))).Should().BeTrue("les lignes de la seconde station ne restent pas en file");
        w2.IsDegraded.Should().BeFalse();
        w2.Dropped.Should().Be(0);
        using (var db = Db())
        {
            (await db.PlaylistEntries.CountAsync(r => r.StationId == ids[0])).Should().Be(7);
            (await db.PlaylistEntries.CountAsync(r => r.StationId == ids[1])).Should().Be(7);

            long taken = await db.PlaylistEntries.AsNoTracking().Where(r => r.StationId == ids[0]).Select(r => r.Id).FirstAsync();
            db.PlaylistEntries.Add(new PlaylistEntryRow { StationId = ids[0], Id = taken, Title = "doublon", Artist = "", FilePath = "/a" });
            var duplicate = () => db.SaveChangesAsync();
            DbErrors.IsRefusedWrite((await duplicate.Should().ThrowAsync<DbUpdateException>()).Which).Should().BeTrue("un doublon est un refus de la base, pas une panne");
        }
    }

    /// <summary>Sur le vrai moteur : le total n'est pas borne a 1 000, y compris en plein texte, et chaque dossier liste ce que l'arbre compte.</summary>
    [SkippableFact]
    public async Task Media_pages_count_everything_and_list_what_the_tree_counts_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using var db = Db();
        await db.Database.MigrateAsync();
        var st = new Station { Code = "PG" + Guid.NewGuid().ToString("N")[..6], Name = "Pages" };
        db.Stations.Add(st);
        await db.SaveChangesAsync();
        var ads = new Category { StationId = st.Id, Code = "PUB", Name = "Publicité", Kind = ItemKind.Ad };
        var ended = new Category { StationId = st.Id, Code = "ETE", Name = "Campagne d'été", Kind = ItemKind.Ad };
        db.Categories.AddRange(ads, ended);
        await db.SaveChangesAsync();
        MediaItem Item(string title, int cat, ItemKind kind, DateTime? end = null) => new()
        {
            StationId = st.Id,
            CategoryId = cat,
            Kind = kind,
            Artist = "Antenne",
            Title = title,
            FilePath = "/pg/" + title,
            FilePathHash = RadioDbContext.HashPath("/pg/" + title),
            DurationMs = 1000,
            SearchText = RadioDbContext.NormalizeSearchText("Antenne", title),
            WaveformPeaks = new byte[64],
            EndDate = end,
        };
        db.MediaItems.AddRange(Enumerable.Range(0, 1_100).Select(i => Item($"Titre {i:0000}", ads.Id, ItemKind.Other)));
        db.MediaItems.Add(Item("Spot passe", ended.Id, ItemKind.Ad, DateTime.UtcNow.AddMonths(-3)));
        await db.SaveChangesAsync();

        var svc = new Radio.Server.Core.MediaLibraryService(Db);
        var tree = await svc.TreeAsync(st.Id);
        foreach (var n in tree.Nodes.Where(n => n.CategoryId is not null || n.Filter is "live" or "expired"))
        {
            var page = await svc.PageAsync(st.Id, new MediaQueryDto(Kind: n.Kind, CategoryId: n.CategoryId, Filter: n.Filter));
            page.Total.Should().Be(n.Count, $"le noeud « {n.Label} » annonce {n.Count} élément(s)");
        }
        (await svc.PageAsync(st.Id, new MediaQueryDto(CategoryId: ads.Id))).Total.Should().Be(1_100);
        (await svc.PageAsync(st.Id, new MediaQueryDto(Text: "antenne titre"))).Total.Should().Be(1_100, "plein texte");
        var last = await svc.PageAsync(st.Id, new MediaQueryDto(CategoryId: ads.Id, OrderBy: "title", Skip: 1_000, Take: 500));
        last.Items.Should().HaveCount(100).And.OnlyContain(i => i.Kind == ItemKind.Other);

        // Tous ex aequo sur la cle de tri : d'une page a l'autre, aucune ligne ne saute ni ne revient.
        var ids = new List<long>();
        for (int skip = 0; skip < 1_100; skip += 500) ids.AddRange((await svc.PageAsync(st.Id, new MediaQueryDto(CategoryId: ads.Id, OrderBy: "year", Skip: skip, Take: 500))).Items.Select(i => i.Id));
        ids.Should().HaveCount(1_100).And.OnlyHaveUniqueItems();

        db.Stations.Remove(await db.Stations.FirstAsync(s => s.Id == st.Id));
        await db.SaveChangesAsync();
    }

    [SkippableFact]
    public async Task Sync_versions_table_is_migrated_and_incremented_atomically_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        int stationId;
        using (var db = Db())
        {
            var st = new Station { Code = "SY" + Guid.NewGuid().ToString("N")[..6], Name = "Synchronisation" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
        }
        async Task<Dictionary<string, long>> Versions() { using var db = Db(); return await SyncVersionStore.ReadAsync(db, stationId); }
        (await Versions()).Values.Should().OnlyContain(v => v == 0, "une station creee n'a encore aucun poste");

        // Comme « radio-server category add » : un contexte et une requete d'increment (ON DUPLICATE KEY UPDATE), deux fois.
        await new Radio.Server.Core.Administration.MediaAdminService(Db).CreateCategoryAsync(stationId, "GOLD", "Classiques", ItemKind.Music, null);
        await new Radio.Server.Core.Administration.MediaAdminService(Db).CreateCategoryAsync(stationId, "CURRENT", "Nouveautés", ItemKind.Music, null);
        (await Versions())[SyncDomains.Categories].Should().Be(2);

        // Transaction explicite sous la strategie de reprise (comme la suppression d'une liste) : un increment, a la validation.
        using (var db = Db())
        {
            await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
            {
                await using var tx = await db.Database.BeginTransactionAsync();
                db.Categories.Add(new Category { StationId = stationId, Code = "TX1", Name = "Tx 1" });
                await db.SaveChangesAsync();
                db.Categories.Add(new Category { StationId = stationId, Code = "TX2", Name = "Tx 2" });
                await db.SaveChangesAsync();
                await tx.CommitAsync();
            });
        }
        (await Versions())[SyncDomains.Categories].Should().Be(3);

        // Increments concurrents (plusieurs processus) : aucun perdu.
        await Task.WhenAll(Enumerable.Range(0, 8).Select(i => new Radio.Server.Core.Administration.MediaAdminService(Db).CreateCategoryAsync(stationId, "PAR" + i, "Parallèle " + i, ItemKind.Music, null)));
        (await Versions())[SyncDomains.Categories].Should().Be(11);
        using (var db = Db())
            (await db.SyncVersions.AsNoTracking().Where(v => v.StationId == stationId).Select(v => v.Domain).ToListAsync()).Should().BeEquivalentTo(new[] { SyncDomains.Categories });
    }

    [SkippableFact]
    public async Task Moving_items_takes_one_transaction_and_one_version_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        int stationId, gold, club;
        List<long> ids;
        using (var db = Db())
        {
            var st = new Station { Code = "MV" + Guid.NewGuid().ToString("N")[..6], Name = "Déplacements" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
            var a = new Category { StationId = stationId, Code = "GOLD", Name = "Gold", Kind = ItemKind.Music };
            var b = new Category { StationId = stationId, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
            db.Categories.AddRange(a, b);
            await db.SaveChangesAsync();
            (gold, club) = (a.Id, b.Id);
            var items = Enumerable.Range(0, 1200).Select(i => new MediaItem
            {
                StationId = stationId,
                CategoryId = gold,
                Kind = ItemKind.Music,
                Title = $"Titre {i}",
                Artist = "Artiste",
                FilePath = $"/mv/{stationId}/{i}.mp3",
                FilePathHash = RadioDbContext.HashPath($"/mv/{stationId}/{i}.mp3"),
                DurationMs = 1000,
                SearchText = "x",
            }).ToList();
            db.MediaItems.AddRange(items);
            db.Clocks.Add(new Clock { StationId = stationId, Code = "MATIN", Name = "Matin", Slots = { new ClockSlot { Position = 1, Kind = ClockSlotKind.Pick, Source = new PickSource { CategoryId = gold } } } });
            await db.SaveChangesAsync();
            ids = items.Select(i => i.Id).ToList();
        }
        async Task<long> Version() { using var db = Db(); return (await SyncVersionStore.ReadAsync(db, stationId))[SyncDomains.Media]; }
        var library = new Radio.Server.Core.MediaLibraryService(Db);
        var admin = new Radio.Server.Core.Administration.MediaAdminService(Db);

        // Plus d'un paquet d'identifiants, des requetes EXISTS/IN reelles, la strategie de reprise de MariaDB.
        var asked = await library.MoveAsync(stationId, new MediaMoveRequest(ids, CategoryId: club));
        asked.Applied.Should().BeFalse();
        asked.ConfirmDetail.Should().Contain("l'horloge MATIN");
        long before = await Version();
        var moved = await library.MoveAsync(stationId, new MediaMoveRequest(ids, CategoryId: club, Confirmed: true));
        moved.Moved.Should().Be(1200);
        moved.KindChanged.Should().Be(1200);
        (await Version()).Should().Be(before + 1);
        using (var db = Db()) (await db.MediaItems.CountAsync(m => m.StationId == stationId && m.CategoryId == club && m.Kind == ItemKind.Jingle)).Should().Be(1200);

        before = await Version();
        await library.UndoMoveAsync(stationId, moved.Undo!);
        (await Version()).Should().Be(before + 1);
        using (var db = Db()) (await db.MediaItems.CountAsync(m => m.StationId == stationId && m.CategoryId == gold && m.Kind == ItemKind.Music)).Should().Be(1200);

        var f1 = await admin.CreateFolderAsync(stationId, "Sélection été");
        var f2 = await admin.CreateFolderAsync(stationId, "Reprises");
        before = await Version();
        (await library.MoveAsync(stationId, new MediaMoveRequest(ids, FolderId: f1.Id))).Moved.Should().Be(1200);
        (await Version()).Should().Be(before + 1);
        before = await Version();
        var between = await library.MoveAsync(stationId, new MediaMoveRequest(ids, FolderId: f2.Id, FromFolderId: f1.Id));
        between.Moved.Should().Be(1200);
        (await Version()).Should().Be(before + 1);
        using (var db = Db())
        {
            (await db.VirtualFolderItems.CountAsync(v => v.VirtualFolderId == f1.Id)).Should().Be(0);
            (await db.VirtualFolderItems.CountAsync(v => v.VirtualFolderId == f2.Id)).Should().Be(1200);
        }
        await library.UndoMoveAsync(stationId, between.Undo!);
        using (var db = Db()) (await db.VirtualFolderItems.CountAsync(v => v.VirtualFolderId == f1.Id)).Should().Be(1200);
        (await admin.DeleteFolderAsync(stationId, f1.Id)).Should().BeTrue();
        using (var db = Db()) (await db.MediaItems.CountAsync(m => m.StationId == stationId)).Should().Be(1200);
    }

    /// <summary>
    /// Creneau « Condition » sur le vrai moteur (contrat 1.30, migration ClockSlotBranches) : les cas s'enregistrent et se relisent dans l'ordre sans
    /// Include (AutoInclude sous Pomelo), la generation les lit, les controles de reference les voient (requetes sur les colonnes de la table fille),
    /// et ils partent avec leur creneau (cle etrangere en cascade).
    /// </summary>
    [SkippableFact]
    public async Task A_condition_slot_is_stored_read_unrolled_and_protected_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        string code = "CD" + Guid.NewGuid().ToString("N")[..6];
        int stationId, music, reserve, folderId;
        long jingle;
        using (var db = Db())
        {
            var st = new Station { Code = code, Name = "Conditions", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
            var mus = new Category { StationId = stationId, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
            var res = new Category { StationId = stationId, Code = "RESERVE", Name = "Réserve", Kind = ItemKind.Music };
            db.Categories.AddRange(mus, res);
            var folder = new VirtualFolder { StationId = stationId, Name = "Sélection", Path = "/Sélection" };
            db.VirtualFolders.Add(folder);
            await db.SaveChangesAsync();
            (music, reserve, folderId) = (mus.Id, res.Id, folder.Id);
            for (int i = 0; i < 300; i++)
            {
                string path = $"/cd/{stationId}/{i}.flac";
                int seconds = 180 + (i * 7) % 61;
                db.MediaItems.Add(new MediaItem
                {
                    StationId = stationId,
                    CategoryId = music,
                    Kind = ItemKind.Music,
                    Title = $"Titre {i:D3}",
                    Artist = $"Artiste {i % 40:D2}",
                    Album = $"Album {i / 12}",
                    Energy = 1 + i % 10,
                    FilePath = path,
                    FilePathHash = RadioDbContext.HashPath(path),
                    DurationMs = seconds * 1000,
                    AutoCueOutMs = seconds * 1000,
                    AutoSegueMs = seconds * 1000 - 4000,
                    SearchText = "x"
                });
            }
            string jinglePath = $"/cd/{stationId}/jingle.wav";
            var j = new MediaItem { StationId = stationId, Kind = ItemKind.Jingle, Title = "Jingle matin", Artist = "", FilePath = jinglePath, FilePathHash = RadioDbContext.HashPath(jinglePath), DurationMs = 8000, SearchText = "j" };
            db.MediaItems.Add(j);
            await db.SaveChangesAsync();
            jingle = j.Id;
        }
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var svc = new Radio.Server.Core.Scheduling.SchedulingService(Db);
        ClockDto Clock(params ClockSlotBranchDto[] cases) => new(0, stationId, "JOUR", "Journée", null, null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, none, null, null),
            new ClockSlotDto(0, 1, ClockSlotKind.Condition, "Selon l'heure", 0, 0, null, null, none, null, null, 1, null, null, cases),
            new ClockSlotDto(0, 2, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(music, null, null, null, null, null, null, null), null, null),
        });
        var cases = new[]
        {
            new ClockSlotBranchDto(127, 0, 12 * 60, ClockSlotKind.Item, jingle, null, "Matin"),
            new ClockSlotBranchDto(1 << 5, 23 * 60, 2 * 60, ClockSlotKind.Pick, null, new PickSourceDto(reserve, null, null, null, null, null, null, null)),
            new ClockSlotBranchDto(1 << 6, 12 * 60, 0, ClockSlotKind.Pick, null, new PickSourceDto(null, folderId, null, null, null, null, "Rock", null)),
        };
        var saved = await svc.SaveClockAsync(Clock(cases));
        saved.Slots[1].Branches.Should().HaveCount(4, "« Sinon » ajouté");
        var read = (await svc.GetClocksAsync(stationId)).Single();
        read.Slots[1].Branches.Should().Equal(saved.Slots[1].Branches, "relus sans Include, dans l'ordre");
        read.Slots[1].Branches![2].Should().Be(new ClockSlotBranchDto(1 << 6, 12 * 60, 1440, ClockSlotKind.Pick, null, new PickSourceDto(null, folderId, null, null, null, null, "Rock", null)));

        // Generation (lecture de la grille et des horloges par LoadContextAsync) : lundi 08:00 a Paris, le jingle du premier cas est au top.
        await svc.SetGridAsync(stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, saved.Id))).ToList());
        var monday = new DateTime(2026, 11, 9, 7, 0, 0, DateTimeKind.Utc);
        var simulated = (await svc.SimulateAsync(stationId, monday, monday.AddHours(1), seed: 4)).Single();
        (simulated.Entries - simulated.MusicEntries).Should().Be(1, "le jingle du cas « Matin »");
        simulated.Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty();
        (await svc.SimulateAsync(stationId, monday.AddHours(8), monday.AddHours(9), seed: 4)).Single().Entries.Should().BeGreaterThan(5, "l'après-midi : sinon, rien, et l'heure se remplit");

        // Controles de reference : requetes reelles sur la table des cas.
        var admin = new Radio.Server.Core.Administration.MediaAdminService(Db);
        (await admin.CategoryDeleteBlockersAsync(stationId))[reserve].Should().Equal("La catégorie RESERVE sert dans les horloges JOUR : changez ces créneaux d'abord.");
        var folderRefused = () => admin.DeleteFolderAsync(stationId, folderId);
        (await folderRefused.Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain("sert dans les horloges JOUR");
        var deletion = await new Radio.Server.Core.MediaDeletionService(Db).DeleteAsync(stationId, new MediaDeleteRequest(new[] { jingle }), "prog");
        deletion.Refused.Should().ContainSingle().Which.Reason.Should().Be("est un élément fixe de l'horloge JOUR : changez ce créneau d'abord");
        using (var db = Db())
        {
            db.MediaItems.Add(new MediaItem { StationId = stationId, Kind = ItemKind.Voicetrack, Title = "Voix", Artist = "", FilePath = $"/cd/{stationId}/voix.wav", FilePathHash = RadioDbContext.HashPath($"/cd/{stationId}/voix.wav"), DurationMs = 5000, SearchText = "v", AddedAt = DateTime.UtcNow.AddDays(-40) });
            await db.SaveChangesAsync();
        }
        (await new Radio.Server.Core.VoiceTracking.VoiceTrackService(Db, Path.GetTempPath()).PurgeAsync(stationId, TimeSpan.FromDays(30))).Should().Be(0, "la requête de purge passe sur MariaDB (voix hors de la racine : jamais effacée)");

        // Reenregistree sans ses cas : les lignes partent ; l'horloge supprimee : plus rien (cascade).
        await svc.SaveClockAsync(Clock(ClockConditions.Otherwise()) with { Id = saved.Id });
        using (var db = Db()) (await db.ClockSlotBranches.CountAsync(b => db.ClockSlots.Any(s => s.Id == b.ClockSlotId && s.ClockId == saved.Id))).Should().Be(1);
        (await admin.CategoryDeleteBlockersAsync(stationId)).Should().NotContainKey(reserve);
        (await admin.DeleteFolderAsync(stationId, folderId)).Should().BeTrue();
        await svc.SaveClockAsync(Clock(cases[0]) with { Id = saved.Id });
        (await svc.DeleteClockAsync(stationId, saved.Id)).Should().BeTrue();
        using (var db = Db()) (await db.ClockSlotBranches.CountAsync(b => b.MediaItemId == jingle)).Should().Be(0, "cascade de la clé étrangère");
        await new Radio.Server.Core.Administration.StationAdminService(Db).DeleteAsync(code);
    }

    /// <summary>
    /// Un poste ancien (contrat 1.29) reecrit une horloge entiere sans savoir ecrire un cas. La garde (« l'horloge en base contient-elle une
    /// condition ? ») est faite par l'ecriture, dans sa transaction et sous le verrou de la ligne de l'horloge : un poste qui pose une condition sur la
    /// meme horloge au meme moment (transaction ouverte, pas encore validee) la fait attendre, et elle voit la condition une fois validee. Avant, la
    /// verification etait une lecture faite hors de la transaction : elle ne voyait rien et l'ecriture passait.
    /// </summary>
    [SkippableFact]
    public async Task A_rewrite_by_an_old_poste_waits_for_a_concurrent_condition_and_refuses_it_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        string code = "CR" + Guid.NewGuid().ToString("N")[..6];
        int stationId, music;
        using (var db = Db())
        {
            var st = new Station { Code = code, Name = "Conditions", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
            var mus = new Category { StationId = stationId, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
            db.Categories.Add(mus);
            await db.SaveChangesAsync();
            music = mus.Id;
        }
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var fill = new ClockSlotDto(0, 1, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(music, null, null, null, null, null, null, null), null, null);
        var svc = new Radio.Server.Core.Scheduling.SchedulingService(Db);
        var plain = await svc.SaveClockAsync(new ClockDto(0, stationId, "JOUR", "Journée", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, none, null, null), fill }));

        // Le poste : sa transaction ajoute un creneau Condition a JOUR et touche la ligne de l'horloge, sans valider encore.
        var held = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var posteWrite = Task.Run(async () =>
        {
            await using var poste = Db();
            await poste.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
            {
                poste.ChangeTracker.Clear();
                await using var tx = await poste.Database.BeginTransactionAsync();
                await poste.Database.ExecuteSqlRawAsync("UPDATE `Clocks` SET `Name` = 'Journée (poste)' WHERE `Id` = {0}", plain.Id);
                var slot = new ClockSlot { ClockId = plain.Id, Position = 2, Kind = ClockSlotKind.Condition, Label = "Selon l'heure" };
                slot.Branches.Add(new ClockSlotBranch { Position = 0, DaysMask = 127, FromMinute = 0, ToMinute = 1440 });
                poste.ClockSlots.Add(slot);
                await poste.SaveChangesAsync();
                held.TrySetResult();
                await release.Task;
                await tx.CommitAsync();
            });
        });
        await held.Task;

        // Le poste ancien reecrit JOUR (par son code) : il attend le verrou de la ligne.
        var rewrite = svc.SaveClockAsync(new ClockDto(0, stationId, "JOUR", "Réécrite", null, null, new[] { fill with { Position = 0 } }), default, callerContract: "1.29");
        (await Task.WhenAny(rewrite, Task.Delay(1500))).Should().NotBeSameAs(rewrite, "l'écriture du poste ancien attend l'autre");
        release.SetResult();
        await posteWrite;

        (await rewrite.Invoking(t => t).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Be(ClockConditions.TooOldPoste);
        var kept = (await svc.GetClocksAsync(stationId)).Single();
        (kept.Name, kept.Slots.Count, kept.Slots[2].Kind).Should().Be(("Journée (poste)", 3, ClockSlotKind.Condition), "rien n'a été écrasé");
        // Sans condition en base, la meme reecriture passe ; le serveur lui-meme (aucune garde) aussi.
        await svc.SaveClockAsync(new ClockDto(kept.Id, stationId, "JOUR", "Serveur", null, null, new[] { fill with { Position = 0 } }));
        (await svc.SaveClockAsync(new ClockDto(0, stationId, "JOUR", "Réécrite", null, null, new[] { fill with { Position = 0 } }), default, callerContract: "1.29")).Name.Should().Be("Réécrite");
        await new Radio.Server.Core.Administration.StationAdminService(Db).DeleteAsync(code);
    }

    [SkippableFact]
    public async Task Schema_matches_the_model_after_migration()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using var db = Db();
        await db.Database.MigrateAsync();
        // Si le modele et les migrations divergent, EF genererait des operations : on verifie qu'il n'y en a aucune.
        var modelDiffer = db.GetService<IMigrationsModelDiffer>();
        var assembly = db.GetService<IMigrationsAssembly>();
        var designModel = db.GetService<IDesignTimeModel>().Model;
        var snapshot = assembly.ModelSnapshot!.Model;
        var initializer = db.GetService<IModelRuntimeInitializer>();
        var snapshotFinal = initializer.Initialize(snapshot);
        var ops = modelDiffer.GetDifferences(snapshotFinal.GetRelationalModel(), designModel.GetRelationalModel());
        ops.Should().BeEmpty("la derniere migration doit refleter le modele courant (sinon : dotnet ef migrations add)");
    }
}
