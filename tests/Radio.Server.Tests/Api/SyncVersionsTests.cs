using System.Net;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Tests.Admin;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Synchronisation des postes (contrat 1.14, ADR-0048), sur une base SQLite de test (<see cref="TestDatabase"/> : fichier, une connexion par contexte) : versions incrementees par
/// l'intercepteur commun a tous les contextes (service, administration web, API, contexte construit comme la ligne de commande), une seule
/// fois par domaine pour un enregistrement en lot, une transaction ou un lot ouvert ; rien pour les statistiques de diffusion ni pour la table
/// des versions elle-meme ; diffusion regroupee par <see cref="SyncBroadcaster"/> (signal du processus, lecture periodique pour un autre
/// processus) ; GET S/sync et POST S/categories.
/// </summary>
public sealed class SyncVersionsTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-sync-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private ApiServer? _api;

    private RadioDbContext Db() => _database.Db();
    /// <summary>Contexte construit comme celui de la ligne de commande (<c>radio-server category add</c>), sur ses propres options.</summary>
    private RadioDbContext CliDb() => new(RadioDbOptions.Build(DbProvider.Sqlite, _database.ConnectionString));

    public async Task InitializeAsync()
    {
        Directory.CreateDirectory(_dir);
        using (var db = Db())
        {
            // Identifiants propres a ce test : le signal du processus est commun a tous les tests qui tournent en parallele (par station).
            _stationId = Random.Shared.Next(100_000, 900_000);
            db.Stations.AddRange(new Station { Id = _stationId, Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" }, new Station { Id = _stationId + 1, Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
        }
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<Dictionary<string, long>> VersionsAsync(int? stationId = null)
    {
        using var db = Db();
        return await SyncVersionStore.ReadAsync(db, stationId ?? _stationId);
    }

    private async Task<long> VersionAsync(string domain) => (await VersionsAsync())[domain];

    private async Task<int> CategoryAsync(string code, ItemKind kind = ItemKind.Music)
        => (await new MediaAdminService(Db).CreateCategoryAsync(_stationId, code, code, kind, null)).Id;

    private async Task AddMediaAsync(int categoryId, int count, ItemKind kind = ItemKind.Music, string prefix = "m")
    {
        using var db = Db();
        for (int i = 0; i < count; i++)
        {
            string path = $"/{prefix}/{Guid.NewGuid():N}.wav";
            int ms = (180 + i % 50) * 1000;
            db.MediaItems.Add(new MediaItem
            {
                StationId = _stationId,
                CategoryId = categoryId,
                Kind = kind,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"{prefix} {i:D4}",
                Artist = kind == ItemKind.Music ? $"Artiste {i % 40:D3}" : "",
                DurationMs = ms,
                AutoCueOutMs = ms,
                SearchText = "x",
            });
        }
        await db.SaveChangesAsync();
    }

    // ------------------------------------------------------------------ increments

    [Fact]
    public async Task Every_domain_starts_at_zero_and_the_full_set_is_always_listed()
    {
        var v = await VersionsAsync();
        v.Keys.Should().BeEquivalentTo(SyncDomains.All);
        v.Values.Should().OnlyContain(x => x == 0);
    }

    [Fact]
    public async Task A_category_created_by_the_service_or_by_a_context_built_like_the_cli_increments_categories_once_each()
    {
        await CategoryAsync("GOLD");
        (await VersionAsync(SyncDomains.Categories)).Should().Be(1);

        // Meme chemin que « radio-server category add » : un autre contexte, sur ses propres options (un autre processus en exploitation).
        await new MediaAdminService(CliDb).CreateCategoryAsync(_stationId, "CURRENT", "Nouveautés", ItemKind.Music, "#6C9CFF");
        var v = await VersionsAsync();
        v[SyncDomains.Categories].Should().Be(2);
        v[SyncDomains.Media].Should().Be(0, "rien d'autre n'a change");
        (await VersionsAsync(_stationId + 1)).Values.Should().OnlyContain(x => x == 0, "l'autre station ne bouge pas");
    }

    [Fact]
    public async Task Each_programming_domain_is_incremented_by_what_touches_it_and_child_rows_find_their_station()
    {
        int music = await CategoryAsync("MUS");
        await AddMediaAsync(music, 40);
        var svc = new SchedulingService(Db);
        var before = await VersionsAsync();
        before[SyncDomains.Media].Should().Be(1, "40 elements en un enregistrement : un seul increment");

        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "MATIN", "Matin", "#E74C3C", null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(music, null, null, null, null, null, null, null), null, null),
        }));
        (await VersionAsync(SyncDomains.Clocks)).Should().Be(1);

        // Creneaux seuls (l'horloge elle-meme ne change pas) : la station est retrouvee par l'horloge.
        await svc.SaveClockAsync(clock with { Slots = clock.Slots.Append(new ClockSlotDto(0, 1, ClockSlotKind.Marker, "Repère", 1_800_000, 0, null, null, none, null, null)).ToList() });
        (await VersionAsync(SyncDomains.Clocks)).Should().Be(2);

        await svc.SetGridAsync(_stationId, new[] { new GridAssignmentDto(1, 8, clock.Id, "default", 0) });
        await svc.SaveTemplateAsync(new MusicTemplateDto(0, _stationId, "SEQ", "Séquence", null, new[] { new MusicTemplateSlotDto(0, 0, "Musique", new PickSourceDto(music, null, null, null, null, null, null, null)) }));
        await svc.SaveRulesAsync(_stationId, (await svc.GetRulesAsync(_stationId)) with { ArtistSeparationMin = 75 });
        await svc.SaveCategoryRuleAsync(new CategoryRuleDto(music, null, 90, null));
        var list = await svc.SaveListAsync(new LogListDto(0, _stationId, "PUB15", "Écran pub H15", 15, 15, 95_000));

        var v = await VersionsAsync();
        v[SyncDomains.Grid].Should().Be(1);
        v[SyncDomains.Sequences].Should().Be(1);
        v[SyncDomains.Rules].Should().Be(2, "regles de la station, puis surcharge d'une categorie retrouvee par la categorie");
        v[SyncDomains.Lists].Should().Be(1);
        v[SyncDomains.Categories].Should().Be(1, "seule la creation de la categorie l'a touchee");

        // Suppression d'une liste : ses cases de grille, creneaux et heures partent par ExecuteDelete, signales a la main dans la transaction.
        await svc.DeleteListAsync(_stationId, list.Id);
        var after = await VersionsAsync();
        after[SyncDomains.Lists].Should().Be(2);
        after[SyncDomains.Grid].Should().Be(2);
        after[SyncDomains.Clocks].Should().Be(3);
        after[SyncDomains.Log].Should().Be(1);
    }

    [Fact]
    public async Task Air_statistics_and_the_versions_table_itself_increment_nothing()
    {
        int music = await CategoryAsync("MUS");
        await AddMediaAsync(music, 3);
        long media = await VersionAsync(SyncDomains.Media);
        using (var db = Db())
        {
            // Passage a l'antenne (as-run) : dernier passage et compteur seulement.
            var m = await db.MediaItems.FirstAsync();
            m.LastPlayedAt = DateTime.UtcNow;
            m.PlayCount++;
            await db.SaveChangesAsync();
            // La table des versions ecrite par le suivi d'EF (jamais en production) ne declenche rien : pas de boucle.
            db.SyncVersions.Add(new SyncVersionRow { StationId = _stationId, Domain = "essai", Version = 1, UpdatedAtUtc = DateTime.UtcNow });
            await db.SaveChangesAsync();
        }
        var v = await VersionsAsync();
        v[SyncDomains.Media].Should().Be(media);
        v.Values.Sum().Should().Be(2, "la categorie et le premier ajout seulement");

        using (var db = Db())
        {
            var m = await db.MediaItems.FirstAsync();
            m.Title = "Titre corrigé";
            await db.SaveChangesAsync();
        }
        (await VersionAsync(SyncDomains.Media)).Should().Be(media + 1, "une vraie modification de la fiche compte");
    }

    [Fact]
    public async Task Station_settings_count_but_the_generation_lock_and_the_measured_latency_do_not()
    {
        await CategoryAsync("COMBLAGES");
        var store = new ServerSettingsStore(Db);
        await store.SetAsync(ServerSettingsStore.FillerShortKey("RADIO"), "COMBLAGES");
        (await VersionAsync(SyncDomains.Settings)).Should().Be(1);
        await store.SetAsync(ServerSettingsStore.StereoToolLatencyKey("RADIO"), "abc:1024");
        await using (await GenerationLock.AcquireAsync(Db, _stationId, "essai", TimeSpan.FromSeconds(1))) { }
        (await VersionAsync(SyncDomains.Settings)).Should().Be(1);
        using (var db = Db())
        {
            (await db.Stations.FirstAsync(s => s.Id == _stationId)).Name = "Ma radio FM";
            await db.SaveChangesAsync();
        }
        (await VersionAsync(SyncDomains.Settings)).Should().Be(2);
    }

    [Fact]
    public async Task A_transaction_or_a_batch_increments_each_domain_once_and_a_rollback_increments_nothing()
    {
        int music = await CategoryAsync("MUS");
        long media = await VersionAsync(SyncDomains.Media);
        using (var db = Db())
        {
            await using var tx = await db.Database.BeginTransactionAsync();
            for (int i = 0; i < 3; i++)
            {
                string path = $"/tx/{i}.wav";
                db.MediaItems.Add(new MediaItem { StationId = _stationId, CategoryId = music, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = "T" + i, Artist = "A", DurationMs = 1000, SearchText = "a" });
                await db.SaveChangesAsync();
            }
            (await VersionAsync(SyncDomains.Media)).Should().Be(media, "rien avant la validation");
            await tx.CommitAsync();
        }
        (await VersionAsync(SyncDomains.Media)).Should().Be(media + 1);

        using (var db = Db())
        {
            await using var tx = await db.Database.BeginTransactionAsync();
            db.Categories.Add(new Category { StationId = _stationId, Code = "ANNULEE", Name = "Annulée" });
            await db.SaveChangesAsync();
            await tx.RollbackAsync();
        }
        (await VersionAsync(SyncDomains.Categories)).Should().Be(1, "transaction annulee");

        await using (SyncBatch.Begin(Db))
        {
            for (int i = 0; i < 4; i++) await CategoryAsync("LOT" + i);
            await AddMediaAsync(music, 5);
            await AddMediaAsync(music, 5);
            (await VersionAsync(SyncDomains.Categories)).Should().Be(1, "le lot n'incremente qu'a sa fermeture");
        }
        var v = await VersionsAsync();
        v[SyncDomains.Categories].Should().Be(2);
        v[SyncDomains.Media].Should().Be(media + 2);
    }

    [Fact]
    public async Task Regenerating_a_period_increments_log_and_voice_once()
    {
        int music = await CategoryAsync("MUS");
        int jingles = await CategoryAsync("JIN", ItemKind.Jingle);
        await AddMediaAsync(music, 200);
        await AddMediaAsync(jingles, 3, ItemKind.Jingle, "j");
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        var before = await VersionsAsync();
        var from = new DateTime(2026, 11, 9, 0, 0, 0, DateTimeKind.Utc);
        var report = await svc.GenerateAsync(_stationId, from, from.AddDays(2), new GenerationOptions(Seed: 3, AllLists: true));
        report.HoursGenerated.Should().Be(48);
        var v = await VersionsAsync();
        v[SyncDomains.Log].Should().Be(before[SyncDomains.Log] + 1, "48 heures generees, un seul increment");
        v[SyncDomains.Voice].Should().Be(before[SyncDomains.Voice] + 1);

        // Regeneration (heures existantes remplacees heure par heure) : toujours un seul increment.
        await svc.GenerateAsync(_stationId, from, from.AddDays(2), new GenerationOptions(Seed: 4, Overwrite: true, AllLists: true));
        (await VersionAsync(SyncDomains.Log)).Should().Be(before[SyncDomains.Log] + 2);
    }

    [Fact]
    public async Task An_old_sqlite_database_gets_the_versions_table_from_migrate()
    {
        string path = Path.Combine(_dir, "ancienne.db");
        var options = RadioDbOptions.Build(DbProvider.Sqlite, $"Data Source={path};Pooling=False");
        using (var db = new RadioDbContext(options))
        {
            await db.Database.EnsureCreatedAsync();
            await db.Database.ExecuteSqlRawAsync("DROP TABLE \"SyncVersions\"");
            db.Stations.Add(new Station { Code = "VIEILLE", Name = "Base 1.13" });
            await db.SaveChangesAsync(); // l'increment echoue sans la table : journalise, l'enregistrement passe quand meme
            (await db.Stations.CountAsync()).Should().Be(1);
        }
        using (var db = new RadioDbContext(options))
        {
            await db.InitializeSchemaAsync(); // radio-server migrate
            await db.InitializeSchemaAsync(); // idempotent
            var old = await db.Stations.SingleAsync();
            db.Categories.Add(new Category { StationId = old.Id, Code = "A", Name = "A" });
            await db.SaveChangesAsync();
            (await SyncVersionStore.ReadAsync(db, old.Id))[SyncDomains.Categories].Should().Be(1);
        }
    }

    // ------------------------------------------------------------------ diffusion

    private SyncBroadcaster Broadcaster(List<SyncVersionsDto> published, TimeSpan? poll = null, TimeSpan? coalesce = null)
        => new(Db, _stationId, "RADIO", v => { lock (published) published.Add(v); }, pollInterval: poll ?? TimeSpan.FromMilliseconds(300), coalesce: coalesce ?? TimeSpan.FromMilliseconds(400));

    private static async Task<List<SyncVersionsDto>> WaitForAsync(List<SyncVersionsDto> published, int count, TimeSpan timeout)
    {
        var until = DateTime.UtcNow + timeout;
        while (DateTime.UtcNow < until)
        {
            lock (published) if (published.Count >= count) return published.ToList();
            await Task.Delay(25);
        }
        lock (published) return published.ToList();
    }

    [Fact]
    public async Task A_joining_post_gets_the_full_versions_then_rapid_changes_arrive_grouped_in_one_message()
    {
        var published = new List<SyncVersionsDto>();
        await using var sync = Broadcaster(published, poll: TimeSpan.FromSeconds(30), coalesce: TimeSpan.FromMilliseconds(900)); // pas de lecture periodique : le signal du processus seul
        sync.Start();
        SyncVersionsDto? full = null;
        await sync.JoinAsync(v => full = v);
        full.Should().NotBeNull();
        full!.Full.Should().BeTrue();
        full.Versions.Should().HaveCount(SyncDomains.All.Count);

        await CategoryAsync("A");
        await CategoryAsync("B");
        int music = await CategoryAsync("C");
        await AddMediaAsync(music, 2);
        var got = await WaitForAsync(published, 1, TimeSpan.FromSeconds(5));
        await Task.Delay(1_200); // rien de plus ne doit arriver pour ces quatre enregistrements
        lock (published) got = published.ToList();
        got.Should().ContainSingle("quatre enregistrements rapproches, un seul message");
        got[0].Full.Should().BeFalse();
        got[0].StationCode.Should().Be("RADIO");
        got[0].Versions.Should().BeEquivalentTo(new Dictionary<string, long> { [SyncDomains.Categories] = 3, [SyncDomains.Media] = 1 }, "les domaines changes et leurs versions seulement");

        await sync.CheckAsync();
        lock (published) published.Should().HaveCount(1, "aucun message quand rien n'a change");
    }

    [Fact]
    public async Task A_change_made_by_another_process_is_found_by_the_periodic_read()
    {
        var published = new List<SyncVersionsDto>();
        await using var sync = Broadcaster(published);
        sync.Start();
        await sync.JoinAsync(_ => { });
        // Ecriture directe dans la table, sans signal : ce que voit un serveur quand « radio-server … » tourne dans un autre processus.
        using (var db = Db())
        {
            await db.Database.OpenConnectionAsync();
            using var cmd = SyncVersionStore.Upsert(db.Database.GetDbConnection(), null, new[] { new SyncChange(_stationId, SyncDomains.Clocks) }, DateTime.UtcNow);
            await cmd.ExecuteNonQueryAsync();
        }
        var got = await WaitForAsync(published, 1, TimeSpan.FromSeconds(5));
        got.Should().ContainSingle().Which.Versions.Should().ContainKey(SyncDomains.Clocks).WhoseValue.Should().Be(1);
    }

    [Fact]
    public async Task Without_any_post_listening_nothing_is_read_and_the_next_post_starts_from_fresh_versions()
    {
        var published = new List<SyncVersionsDto>();
        await using var sync = Broadcaster(published);
        sync.Start();
        await sync.JoinAsync(_ => { });
        sync.Leave();
        await CategoryAsync("SANSPOSTE");
        await Task.Delay(800);
        lock (published) published.Should().BeEmpty("personne n'ecoute");
        SyncVersionsDto? full = null;
        await sync.JoinAsync(v => full = v);
        full!.Versions[SyncDomains.Categories].Should().Be(1, "le poste qui arrive lit les versions du moment");
        await Task.Delay(800);
        lock (published) published.Should().BeEmpty("le changement fait avant son arrivee est dans ses versions completes");
    }

    // ------------------------------------------------------------------ API et administration web

    private async Task StartApiAsync()
    {
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    [Fact]
    public async Task Categories_created_by_the_web_administration_and_by_the_api_show_in_get_sync()
    {
        await StartApiAsync();
        using var prog = new ApiClient(_api!.BaseAddress);
        await prog.LoginAsync("prog", "motdepasse6", "test");
        var first = await prog.GetAsync<SyncVersionsDto>("/api/stations/RADIO/sync");
        first.Full.Should().BeTrue();
        first.StationCode.Should().Be("RADIO");
        first.Versions[SyncDomains.Categories].Should().Be(0);

        // Administration web : le formulaire de la page Médiathèque, jeton antiforgery compris.
        using (var web = new AdminBrowser(_api.BaseAddress))
        {
            (await web.LoginAsync("admin", "motdepasse1")).StatusCode.Should().Be(HttpStatusCode.Redirect);
            var post = await web.PostAsync("/admin/mediatheque?station=RADIO", "/admin/mediatheque?station=RADIO&handler=CreateCategory",
                ("CategoryCode", "WEB"), ("CategoryName", "Créée par l'administration"), ("CategoryKind", "Music"), ("CategoryColor", ""));
            post.StatusCode.Should().Be(HttpStatusCode.Redirect, await post.Content.ReadAsStringAsync());
        }
        (await prog.GetAsync<SyncVersionsDto>("/api/stations/RADIO/sync")).Versions[SyncDomains.Categories].Should().Be(1);

        // API (contrat 1.14) : POST S/categories, programmateur.
        var created = await prog.PostAsync<CategoryDto>("/api/stations/RADIO/categories", new CategoryCreateRequest("API", "Créée par l'API", ItemKind.Jingle, "#6c9cff"));
        created.Code.Should().Be("API");
        created.Kind.Should().Be(ItemKind.Jingle);
        created.Color.Should().Be("#6C9CFF");
        (await prog.GetAsync<List<CategoryDto>>("/api/stations/RADIO/categories")).Select(c => c.Code).Should().Contain(new[] { "WEB", "API" });
        (await prog.GetAsync<SyncVersionsDto>("/api/stations/RADIO/sync")).Versions[SyncDomains.Categories].Should().Be(2);

        var duplicate = await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<CategoryDto>("/api/stations/RADIO/categories", new CategoryCreateRequest("api")));
        duplicate.Status.Should().Be(HttpStatusCode.Conflict);
        using var host = new ApiClient(_api.BaseAddress);
        await host.LoginAsync("julie", "motdepasse2", "test");
        (await Assert.ThrowsAsync<ApiException>(() => host.PostAsync<CategoryDto>("/api/stations/RADIO/categories", new CategoryCreateRequest("HOTE")))).Status.Should().Be(HttpStatusCode.Forbidden);
        (await host.GetAsync<SyncVersionsDto>("/api/stations/RADIO/sync")).Versions[SyncDomains.Categories].Should().Be(2, "un animateur lit les versions");
        using (var db = Db())
            (await db.Audit.AsNoTracking().Where(a => a.Action == "category.create").Select(a => a.Success).ToListAsync()).Should().Equal(true, true, false);

        // Contrat 1.25 : GET S/categories dit ce qui empêche chaque suppression, DELETE S/categories/{id} supprime une catégorie vide et inutilisée.
        var api = (await prog.GetAsync<List<CategoryDto>>("/api/stations/RADIO/categories")).Single(c => c.Code == "API");
        api.DeleteBlockers.Should().NotBeNull().And.BeEmpty("vide et inutilisée");
        (await Assert.ThrowsAsync<ApiException>(() => host.DeleteAsync<CategoryDto>($"/api/stations/RADIO/categories/{api.Id}"))).Status.Should().Be(HttpStatusCode.Forbidden, "droit mediatheque.classer");
        using (var db = Db())
        {
            db.MediaItems.Add(new MediaItem { StationId = api.StationId, CategoryId = api.Id, Kind = ItemKind.Jingle, Artist = "", Title = "Jingle", FilePath = "/m/j.flac", FilePathHash = "hj", DurationMs = 5000, SearchText = "jingle" });
            await db.SaveChangesAsync();
        }
        (await prog.GetAsync<List<CategoryDto>>("/api/stations/RADIO/categories")).Single(c => c.Code == "API").DeleteBlockers.Should().ContainSingle().Which.Should().Contain("porte encore 1 élément");
        var refused = await Assert.ThrowsAsync<ApiException>(() => prog.DeleteAsync<CategoryDto>($"/api/stations/RADIO/categories/{api.Id}"));
        refused.Status.Should().Be(HttpStatusCode.Conflict);
        refused.Message.Should().Contain("porte encore 1 élément");
        using (var db = Db())
        {
            db.MediaItems.RemoveRange(db.MediaItems.Where(m => m.CategoryId == api.Id));
            await db.SaveChangesAsync();
        }
        var deleted = await prog.DeleteAsync<CategoryDto>($"/api/stations/RADIO/categories/{api.Id}");
        deleted.Code.Should().Be("API");
        (await prog.GetAsync<List<CategoryDto>>("/api/stations/RADIO/categories")).Select(c => c.Code).Should().NotContain("API");
        (await prog.GetAsync<SyncVersionsDto>("/api/stations/RADIO/sync")).Versions[SyncDomains.Categories].Should().Be(3, "la suppression fait avancer la version des catégories");
        (await Assert.ThrowsAsync<ApiException>(() => prog.DeleteAsync<CategoryDto>($"/api/stations/RADIO/categories/{api.Id}"))).Status.Should().Be(HttpStatusCode.NotFound);
        using (var db = Db())
            (await db.Audit.AsNoTracking().Where(a => a.Action == "category.delete").Select(a => a.Success).ToListAsync()).Should().Equal(false, true);
    }
}
