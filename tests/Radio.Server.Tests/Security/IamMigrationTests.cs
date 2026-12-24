using System.Security.Claims;
using System.Text.Json;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Security;

/// <summary>Passage des comptes aux regles sur SQLite : ce qu'une base d'avant devient, sans rien perdre, et ce qu'une image plus ancienne relit.</summary>
public sealed class IamMigrationTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        using var db = Db();
        await db.Database.EnsureCreatedAsync();
        db.Stations.AddRange(new Station { Code = "RADIO", Name = "Radio" }, new Station { Code = "DEUX", Name = "Deux" });
        await db.SaveChangesAsync();
    }

    public Task DisposeAsync() { _database.Dispose(); return Task.CompletedTask; }

    /// <summary>Un compte tel que l'ecrit une image d'avant : aucune des colonnes nouvelles.</summary>
    internal static Task InsertOldAccountAsync(RadioDbContext db, string name, UserRole role, string stations, bool enabled = true)
        => db.Database.ExecuteSqlRawAsync(
            "INSERT INTO Users (Username, DisplayName, PasswordHash, Role, IsEnabled, AllowedStations, CreatedAtUtc) VALUES ({0}, {1}, {2}, {3}, {4}, {5}, {6})",
            name, name, UserService.Hash("motdepasse-ancien"), (int)role, enabled, stations, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));

    [Fact]
    public async Task An_old_database_gets_the_exact_rights_of_each_account_and_loses_nothing()
    {
        using (var db = Db())
        {
            await InsertOldAccountAsync(db, "chef", UserRole.Admin, "");
            await InsertOldAccountAsync(db, "regie", UserRole.Admin, "RADIO");
            await InsertOldAccountAsync(db, "prog", UserRole.Programmer, "");
            await InsertOldAccountAsync(db, "julie", UserRole.Host, "RADIO,DEUX");
            await InsertOldAccountAsync(db, "visiteur", UserRole.Observer, "");
            await InsertOldAccountAsync(db, "parti", UserRole.Admin, "", enabled: false);
        }
        (await IamAccounts.MigrateAsync(Db)).Should().Be(6);

        var users = new UserService(Db);
        var all = (await users.ListAsync()).ToDictionary(u => u.Username);
        all["chef"].IsSuperAdmin.Should().BeTrue("un ancien administrateur sans restriction de station devient super administrateur");
        all["chef"].Rules.Should().BeEmpty();
        all["regie"].IsSuperAdmin.Should().BeFalse();
        all["parti"].IsSuperAdmin.Should().BeTrue();
        all["parti"].Access().CanAnywhere(Perm.AntenneVoir).Should().BeFalse("toujours désactivé");
        foreach (var (name, role, stations) in new[] { ("regie", UserRole.Admin, new[] { "RADIO" }), ("prog", UserRole.Programmer, Array.Empty<string>()), ("julie", UserRole.Host, new[] { "RADIO", "DEUX" }), ("visiteur", UserRole.Observer, Array.Empty<string>()) })
        {
            var expected = new AccountAccess(true, false, LegacyRoles.Rules(role, stations));
            all[name].Rules.Should().BeEquivalentTo(LegacyRoles.Rules(role, stations), name);
            foreach (var p in PermissionCatalog.All)
                foreach (string? station in new[] { null, "RADIO", "DEUX" })
                    all[name].Access().Can(p.Code, station).Should().Be(expected.Can(p.Code, station), $"{name} {p.Code} {station}");
        }

        // Rien d'efface : les colonnes historiques n'ont pas bouge.
        using (var db = Db())
        {
            var rows = await db.Users.AsNoTracking().ToDictionaryAsync(u => u.Username);
            rows["regie"].Role.Should().Be(UserRole.Admin);
            rows["regie"].AllowedStations.Should().Be("RADIO");
            rows["julie"].Role.Should().Be(UserRole.Host);
            rows["julie"].AllowedStations.Should().Be("RADIO,DEUX");
            rows["parti"].IsEnabled.Should().BeFalse();
            rows["chef"].PasswordHash.Should().NotBeNullOrEmpty();
            // Chaque reprise est au journal.
            (await db.Audit.AsNoTracking().Where(a => a.Action == IamAccounts.AuditAction).CountAsync()).Should().Be(6);
        }
        (await users.CheckPasswordAsync("julie", "motdepasse-ancien")).Should().NotBeNull();
    }

    [Fact]
    public async Task Migrating_again_changes_nothing_and_keeps_a_refusal_set_by_hand()
    {
        using (var db = Db()) await InsertOldAccountAsync(db, "julie", UserRole.Host, "RADIO");
        (await IamAccounts.MigrateAsync(Db)).Should().Be(1);
        (await IamAccounts.MigrateAsync(Db)).Should().Be(0, "idempotente : elle s'exécute à chaque démarrage");

        var users = new UserService(Db);
        var julie = (await users.ListAsync()).Single();
        await users.ChangeAsync(new UserUpsertRequest("julie", "Julie", null, julie.Role, true, null, false, julie.Rules!.Append(new PermissionRuleDto(Perm.PigesTelecharger, "RADIO", true)).ToList()));
        (await IamAccounts.MigrateAsync(Db)).Should().Be(0);
        (await users.ListAsync()).Single().Access().Can(Perm.PigesTelecharger, "RADIO").Should().BeFalse("le refus posé à la main reste");
    }

    [Fact]
    public async Task A_change_made_by_an_older_image_wins_on_the_way_back()
    {
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse-1", UserRole.Host, true, new[] { "RADIO" }));
        // L'image d'avant, apres un retour arriere : elle change le role par SQL, et cree un compte sans les nouvelles colonnes.
        using (var db = Db())
        {
            await db.Database.ExecuteSqlRawAsync("UPDATE Users SET Role = {0} WHERE Username = 'julie'", (int)UserRole.Programmer);
            await InsertOldAccountAsync(db, "nouveau", UserRole.Observer, "DEUX");
        }
        // De retour sur la nouvelle image : au prochain demarrage, ou a la premiere lecture de droits.
        var access = new AccessService(Db);
        int julieId = (await users.ListAsync()).Single(u => u.Username == "julie").Id;
        (await access.ForAsync(julieId)).Can(Perm.ProgrammationGrille, "RADIO").Should().BeTrue("repris tout de suite à la lecture");
        (await IamAccounts.MigrateAsync(Db)).Should().Be(1, "reste le nouveau compte");
        (await users.ListAsync()).Single(u => u.Username == "nouveau").Access().Can(Perm.AntenneVoir, "DEUX").Should().BeTrue();
        (await users.ListAsync()).Single(u => u.Username == "nouveau").Access().Can(Perm.AntenneVoir, "RADIO").Should().BeFalse();
    }

    [Fact]
    public async Task What_an_older_image_rereads_never_gives_more_than_the_rules()
    {
        var users = new UserService(Db);
        // Un droit retire : l'ancien role descend.
        var host = await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse-1", UserRole.Host, true, null));
        await users.ChangeAsync(new UserUpsertRequest("julie", "Julie", null, host.Role, true, null, false, host.Rules!.Append(new PermissionRuleDto(Perm.PigesTelecharger, null, true)).ToList()));
        // Aucun droit : aucune station pour une ancienne image.
        await users.ChangeAsync(new UserUpsertRequest("rien", "Rien", "motdepasse-2", UserRole.Observer, true, null, false, Array.Empty<PermissionRuleDto>()));
        // Tout l'administrateur par station, sans le drapeau : ses stations sont nommees, une ancienne image ne lui donne pas tout le serveur.
        await users.ChangeAsync(new UserUpsertRequest("regie", "Régie", "motdepasse-3", UserRole.Observer, true, null, false, LegacyRoles.Rules(UserRole.Admin, null)));
        using var db = Db();
        var rows = await db.Users.AsNoTracking().ToDictionaryAsync(u => u.Username);
        rows["julie"].Role.Should().Be(UserRole.Observer);
        rows["julie"].AllowedStations.Should().BeEmpty();
        rows["rien"].Role.Should().Be(UserRole.Observer);
        rows["rien"].AllowedStations.Should().Be(LegacyRoles.NoStation);
        rows["regie"].Role.Should().Be(UserRole.Admin);
        rows["regie"].AllowedStations.Split(',').Should().BeEquivalentTo("RADIO", "DEUX");
        rows.Values.Should().OnlyContain(u => IamAccounts.IsCurrent(u));
    }

    [Fact]
    public async Task A_token_and_a_session_stay_readable_by_an_older_image()
    {
        var users = new UserService(Db);
        var dto = await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse-1", UserRole.Host, true, new[] { "RADIO" }));
        var row = await users.GetAsync(dto.Id);
        var tokens = new TokenService(new byte[32]);
        string token = tokens.Issue(row!, out _);
        using var payload = JsonDocument.Parse(Convert.FromBase64String(Pad(token.Split('.')[1])));
        payload.RootElement.GetProperty("role").GetString().Should().Be("Host", "une image d'avant exige ce champ pour reconnaître le jeton");
        payload.RootElement.GetProperty("stations").GetString().Should().Be("RADIO");
        tokens.Validate(token)!.FindFirstValue(ClaimTypes.Name).Should().Be("julie");
        var cookie = AdminAuth.Principal(row!, DateTime.UtcNow);
        cookie.FindFirstValue(ClaimTypes.Role).Should().Be("Host");
        cookie.FindFirstValue("stations").Should().Be("RADIO");

        static string Pad(string s) { s = s.Replace('-', '+').Replace('_', '/'); return s.PadRight(s.Length + ((4 - (s.Length % 4)) % 4), '='); }
    }

    [Fact]
    public async Task Deleting_an_account_or_a_station_takes_its_rules_with_it()
    {
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse-1", UserRole.Host, true, new[] { "RADIO", "DEUX" }));
        await users.UpsertAsync(new UserUpsertRequest("marc", "Marc", "motdepasse-2", UserRole.Host, true, new[] { "RADIO" }));
        await new Radio.Server.Core.Administration.StationAdminService(Db).DeleteAsync("DEUX");
        (await users.ListAsync()).Single(u => u.Username == "julie").Rules.Should().OnlyContain(r => r.Station != "DEUX", "une station recréée sous le même code ne rend rien à personne");
        await users.DeleteAsync("marc");
        using var db = Db();
        (await db.UserPermissions.AsNoTracking().Select(r => r.UserId).Distinct().CountAsync()).Should().Be(1);
    }

    [Fact]
    public async Task An_old_sqlite_file_is_completed_by_migrate()
    {
        // Une base SQLite d'avant : sans la table ni les colonnes. EnsureCreated ne complete pas un schema existant : InitializeSchemaAsync le fait.
        using (var db = Db())
        {
            await db.Database.ExecuteSqlRawAsync("DROP TABLE UserPermissions");
            await db.Database.ExecuteSqlRawAsync("ALTER TABLE Users DROP COLUMN IamStamp");
            await db.Database.ExecuteSqlRawAsync("ALTER TABLE Users DROP COLUMN IsSuperAdmin");
            await InsertOldAccountAsync(db, "chef", UserRole.Admin, "");
        }
        using (var db = Db()) await db.InitializeSchemaAsync();
        (await IamAccounts.MigrateAsync(Db)).Should().Be(1);
        (await new UserService(Db).ListAsync()).Single().IsSuperAdmin.Should().BeTrue();
    }

    /// <summary>Un droit de l'assistant retire, reste en base, ferait refuser toute modification du compte : l'initialisation l'efface, et lui seul.</summary>
    [Fact]
    public async Task Rights_of_the_removed_assistant_are_erased_from_an_old_sqlite_file()
    {
        using (var db = Db())
        {
            await InsertOldAccountAsync(db, "chef", UserRole.Admin, "");
            int id = (await db.Users.SingleAsync()).Id;
            db.UserPermissions.Add(new UserPermissionRow { UserId = id, Pattern = "assistant.converser", Station = "" });
            db.UserPermissions.Add(new UserPermissionRow { UserId = id, Pattern = Perm.AntenneVoir, Station = "" });
            await db.SaveChangesAsync();
        }
        using (var db = Db()) await db.InitializeSchemaAsync();
        using (var db = Db()) (await db.UserPermissions.Select(p => p.Pattern).ToListAsync()).Should().Equal(Perm.AntenneVoir);
    }
}

/// <summary>Le meme passage sur le fournisseur de production (ignore sans MariaDB) : la migration EF, une insertion d'image ancienne, le dernier super administrateur sous des requetes simultanees.</summary>
[Collection("mariadb")]
public sealed class IamMariaDbTests
{
    private readonly MariaDbFixture _fx;

    public IamMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!));

    private static string Unique(string prefix) => prefix + Guid.NewGuid().ToString("N")[..10];

    /// <summary>Des comptes d'autres tests sur cette base jetable : on repart sans super administrateur actif, pour que la regle du dernier se voie.</summary>
    private async Task NoOtherSuperAsync()
    {
        using var db = Db();
        await db.Database.MigrateAsync();
        await db.Users.Where(u => u.IsSuperAdmin).ExecuteUpdateAsync(s => s.SetProperty(u => u.IsEnabled, false));
    }

    [SkippableFact]
    public async Task The_migration_runs_and_an_old_account_gets_its_rules()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db())
        {
            await db.Database.MigrateAsync();
            string chef = Unique("chef"), julie = Unique("julie");
            await IamMigrationTests.InsertOldAccountAsync(db, chef, UserRole.Admin, "");
            await IamMigrationTests.InsertOldAccountAsync(db, julie, UserRole.Host, "RADIO");
            await IamAccounts.MigrateAsync(Db);
            var users = (await new UserService(Db).ListAsync()).ToDictionary(u => u.Username);
            users[chef].IsSuperAdmin.Should().BeTrue();
            users[julie].IsSuperAdmin.Should().BeFalse();
            users[julie].Access().Can(Perm.AntennePiloter, "RADIO").Should().BeTrue();
            users[julie].Access().Can(Perm.AntennePiloter, "DEUX").Should().BeFalse();
            users[julie].Rules.Should().BeEquivalentTo(LegacyRoles.Rules(UserRole.Host, new[] { "RADIO" }));
            (await IamAccounts.MigrateAsync(Db)).Should().Be(0);
            // Une ligne supprimee emporte ses regles, cascade de la base.
            await db.Users.Where(u => u.Username == julie).ExecuteDeleteAsync();
            (await db.UserPermissions.AsNoTracking().AnyAsync(r => r.UserId == users[julie].Id)).Should().BeFalse();
        }
    }

    [SkippableFact]
    public async Task The_last_super_administrator_survives_simultaneous_requests_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        await LastSuperAdminTests.ExactlyOneSurvivesAsync(Db, NoOtherSuperAsync, rounds: 8);
    }

    [SkippableFact]
    public async Task A_change_of_rights_is_seen_by_another_process_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        string name = Unique("julie");
        var writer = new UserService(Db);
        var dto = await writer.UpsertAsync(new UserUpsertRequest(name, name, "motdepasse-1", UserRole.Host, true, new[] { "RADIO" }));
        var now = DateTime.UtcNow;
        var other = new AccessService(Db, TimeSpan.FromSeconds(30), () => now);
        (await other.ForAsync(dto.Id)).Can(Perm.AntennePiloter, "RADIO").Should().BeTrue();
        await writer.ChangeAsync(new UserUpsertRequest(name, name, null, dto.Role, true, null, false, Array.Empty<PermissionRuleDto>()));
        (await other.ForAsync(dto.Id)).Can(Perm.AntennePiloter, "RADIO").Should().BeTrue("encore dans son cache");
        now = now.AddSeconds(31);
        (await other.ForAsync(dto.Id)).Can(Perm.AntennePiloter, "RADIO").Should().BeFalse("relu à l'expiration");
    }
}
