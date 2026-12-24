using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Security;

/// <summary>On n'accorde que ce qu'on detient : droits effectifs, jokers, stations, retrait d'un refus, drapeau. Sur le service, sans API.</summary>
public sealed class EscalationGuardTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private UserService _users = null!;

    private RadioDbContext Db() => new(_database.Options);

    /// <summary>« chef » : gere les comptes, et n'a que RADIO, sans forcer l'antenne.</summary>
    private static readonly PermissionRuleDto[] ChefRules =
    {
        new(Perm.ComptesVoir), new(Perm.ComptesCreer), new(Perm.ComptesModifier), new(Perm.ComptesDroits), new(Perm.ComptesSecurite), new(Perm.ComptesSupprimer),
        new(Perm.AntenneVoir, "RADIO"), new(Perm.AntennePiloter, "RADIO"), new(Perm.PigesEcouter, "RADIO"),
    };

    private static UserUpsertRequest Rights(string name, IReadOnlyList<PermissionRuleDto> rules, bool? super = false, bool enabled = true, string? password = null)
        => new(name, name, password, UserRole.Observer, enabled, null, super, rules);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.AddRange(new Station { Code = "RADIO", Name = "Radio" }, new Station { Code = "DEUX", Name = "Deux" });
            await db.SaveChangesAsync();
        }
        _users = new UserService(Db);
        await _users.UpsertAsync(new UserUpsertRequest("racine", "Racine", "motdepasse-0", UserRole.Admin, true, null));
        await _users.UpsertAsync(Rights("chef", ChefRules, password: "motdepasse-1"));
        await _users.UpsertAsync(Rights("julie", Array.Empty<PermissionRuleDto>(), password: "motdepasse-2"));
    }

    public Task DisposeAsync() { _database.Dispose(); return Task.CompletedTask; }

    private Func<Task> AsChef(params PermissionRuleDto[] rules) => () => _users.ChangeAsync(Rights("julie", rules), "chef");

    [Fact]
    public async Task What_the_actor_holds_can_be_given_and_nothing_else()
    {
        await AsChef(new PermissionRuleDto(Perm.AntenneVoir, "RADIO"), new PermissionRuleDto(Perm.PigesEcouter, "RADIO")).Should().NotThrowAsync();
        (await AsChef(new PermissionRuleDto(Perm.AntenneForcer, "RADIO")).Should().ThrowAsync<EscalationException>()).Which.Message.Should().Contain("Forcer la prise d'antenne");
        await AsChef(new PermissionRuleDto(Perm.AntenneVoir, "DEUX")).Should().ThrowAsync<EscalationException>("pas sur cette station");
        await AsChef(new PermissionRuleDto(Perm.AntenneVoir)).Should().ThrowAsync<EscalationException>("toutes les stations demandent de le détenir partout");
        await AsChef(new PermissionRuleDto(Perm.ServeurJournal)).Should().ThrowAsync<EscalationException>();
    }

    [Fact]
    public async Task A_joker_is_worth_everything_it_covers()
    {
        await AsChef(new PermissionRuleDto("antenne.*", "RADIO")).Should().ThrowAsync<EscalationException>("antenne.forcer n'est pas détenu");
        await AsChef(new PermissionRuleDto("*", "RADIO")).Should().ThrowAsync<EscalationException>();
        await AsChef(new PermissionRuleDto("*")).Should().ThrowAsync<EscalationException>();
        await AsChef(new PermissionRuleDto("comptes.*")).Should().NotThrowAsync("il détient toute la catégorie");
        await AsChef(new PermissionRuleDto("applications.*")).Should().ThrowAsync<EscalationException>();
        await AsChef(new PermissionRuleDto("applications.wiki")).Should().ThrowAsync<EscalationException>();
    }

    [Fact]
    public async Task Removing_a_refusal_grants_as_much_as_adding_an_authorisation()
    {
        // Le compte large et son refus, poses par le super administrateur.
        await _users.ChangeAsync(Rights("julie", new[] { new PermissionRuleDto("antenne.*"), new PermissionRuleDto(Perm.AntenneForcer, null, true) }));
        await AsChef(new PermissionRuleDto("antenne.*")).Should().ThrowAsync<EscalationException>("retirer le refus accorderait antenne.forcer");
        // Ajouter un refus, retirer ce qu'on ne detient pas : permis, ce n'est pas accorder.
        await AsChef(new PermissionRuleDto("antenne.*"), new PermissionRuleDto(Perm.AntenneForcer, null, true), new PermissionRuleDto(Perm.AntennePiloter, null, true)).Should().NotThrowAsync();
        await AsChef(new PermissionRuleDto(Perm.AntenneForcer, null, true)).Should().NotThrowAsync();
    }

    [Fact]
    public async Task What_the_account_already_had_does_not_count_against_the_actor()
    {
        await _users.ChangeAsync(Rights("julie", new[] { new PermissionRuleDto(Perm.ServeurAlertes), new PermissionRuleDto(Perm.AntenneVoir, "RADIO") }));
        // chef ne detient pas serveur.alertes, mais le compte l'a deja : il peut toucher au reste.
        await AsChef(new PermissionRuleDto(Perm.ServeurAlertes), new PermissionRuleDto(Perm.PigesEcouter, "RADIO")).Should().NotThrowAsync();
        var kept = (await _users.ListAsync()).Single(u => u.Username == "julie");
        kept.Access().Can(Perm.ServeurAlertes).Should().BeTrue();
        kept.Access().Can(Perm.PigesEcouter, "RADIO").Should().BeTrue();
        kept.Access().Can(Perm.AntenneVoir, "RADIO").Should().BeFalse();
        // Mais prendre ce compte plus large par son mot de passe reviendrait a s'accorder ce droit.
        var reset = () => _users.ChangeAsync(new UserUpsertRequest("julie", "julie", "motdepasse-9", kept.Role, true, null, false, kept.Rules), "chef");
        (await reset.Should().ThrowAsync<EscalationException>()).Which.Message.Should().Contain("mot de passe");
    }

    [Fact]
    public async Task The_flag_and_a_super_administrator_are_out_of_reach_of_anyone_else()
    {
        var grant = () => _users.ChangeAsync(Rights("julie", Array.Empty<PermissionRuleDto>(), super: true), "chef");
        await grant.Should().ThrowAsync<EscalationException>();
        var demote = () => _users.ChangeAsync(Rights("racine", Array.Empty<PermissionRuleDto>(), super: false), "chef");
        await demote.Should().ThrowAsync<EscalationException>();
        var disable = () => _users.ChangeAsync(new UserUpsertRequest("racine", "racine", null, UserRole.Admin, false, null, true, Array.Empty<PermissionRuleDto>()), "chef");
        await disable.Should().ThrowAsync<EscalationException>();
        var rename = () => _users.ChangeAsync(new UserUpsertRequest("racine", "Autre nom", null, UserRole.Admin, true, null, true, Array.Empty<PermissionRuleDto>()), "chef");
        await rename.Should().ThrowAsync<EscalationException>();
        var reset = () => _users.ChangeAsync(new UserUpsertRequest("racine", "Racine", "motdepasse-pirate", UserRole.Admin, true, null, true, Array.Empty<PermissionRuleDto>()), "chef");
        await reset.Should().ThrowAsync<EscalationException>();
        var delete = () => _users.DeleteAsync("racine", "chef");
        await delete.Should().ThrowAsync<EscalationException>();
        (await _users.CheckPasswordAsync("racine", "motdepasse-0")).Should().NotBeNull();

        // Un super administrateur accorde le drapeau, sans restriction.
        await _users.ChangeAsync(Rights("julie", Array.Empty<PermissionRuleDto>(), super: true), "racine");
        (await _users.ListAsync()).Single(u => u.Username == "julie").IsSuperAdmin.Should().Be(true);
    }

    [Fact]
    public async Task Nobody_changes_their_own_rights()
    {
        var self = () => _users.ChangeAsync(Rights("chef", ChefRules.Append(new PermissionRuleDto("*")).ToList()), "chef");
        (await self.Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain("vos propres droits");
        var selfDisable = () => _users.ChangeAsync(Rights("chef", ChefRules, enabled: false), "chef");
        await selfDisable.Should().ThrowAsync<InvalidOperationException>();
        var selfLess = () => _users.ChangeAsync(Rights("chef", Array.Empty<PermissionRuleDto>()), "chef");
        await selfLess.Should().ThrowAsync<InvalidOperationException>("ni pour en retirer : personne ne s'enferme dehors par mégarde");
    }

    [Fact]
    public async Task Each_kind_of_change_asks_for_its_own_permission()
    {
        // « modif » change les profils, mais pas les droits ni les mots de passe, et ne cree rien.
        await _users.ChangeAsync(Rights("modif", new[] { new PermissionRuleDto(Perm.ComptesVoir), new PermissionRuleDto(Perm.ComptesModifier) }, password: "motdepasse-3"));
        var julie = (await _users.ListAsync()).Single(u => u.Username == "julie");
        await _users.ChangeAsync(new UserUpsertRequest("julie", "Julie M.", null, julie.Role, true, null, false, julie.Rules), "modif");
        (await _users.ListAsync()).Single(u => u.Username == "julie").DisplayName.Should().Be("Julie M.");
        var rights = () => _users.ChangeAsync(Rights("julie", new[] { new PermissionRuleDto(Perm.ComptesVoir) }), "modif");
        (await rights.Should().ThrowAsync<AccountPermissionException>()).Which.Permission.Should().Be(Perm.ComptesDroits);
        var password = () => _users.ChangeAsync(new UserUpsertRequest("julie", "Julie M.", "motdepasse-4", julie.Role, true, null, false, julie.Rules), "modif");
        (await password.Should().ThrowAsync<AccountPermissionException>()).Which.Permission.Should().Be(Perm.ComptesSecurite);
        var create = () => _users.ChangeAsync(Rights("neuf", Array.Empty<PermissionRuleDto>(), password: "motdepasse-5"), "modif");
        (await create.Should().ThrowAsync<AccountPermissionException>()).Which.Permission.Should().Be(Perm.ComptesCreer);
        var delete = () => _users.DeleteAsync("julie", "modif");
        (await delete.Should().ThrowAsync<AccountPermissionException>()).Which.Permission.Should().Be(Perm.ComptesSupprimer);
    }

    [Fact]
    public async Task An_old_client_cannot_escalate_through_the_role_shortcut()
    {
        // Poste de moins de 1.21 : il envoie un role. Administrateur sans station = le drapeau : refuse.
        var admin = () => _users.ChangeAsync(new UserUpsertRequest("julie", "julie", null, UserRole.Admin, true, null), "chef");
        await admin.Should().ThrowAsync<EscalationException>();
        var host = () => _users.ChangeAsync(new UserUpsertRequest("julie", "julie", null, UserRole.Host, true, new[] { "RADIO" }), "chef");
        await host.Should().ThrowAsync<EscalationException>("l'ancien animateur demande plus que ce que chef détient sur RADIO");
        // Renvoyer ce qu'il a lu ne change rien, meme sans droit de changer les droits.
        var julie = (await _users.ListAsync()).Single(u => u.Username == "julie");
        await _users.ChangeAsync(new UserUpsertRequest("julie", "Julie", null, julie.Role, true, julie.AllowedStations), "chef");
        (await _users.ListAsync()).Single(u => u.Username == "julie").Rules.Should().BeEmpty();
    }

    [Fact]
    public async Task The_audit_says_before_and_after_and_never_a_secret()
    {
        var created = await _users.ChangeAsync(Rights("marc", new[] { new PermissionRuleDto(Perm.AntenneVoir, "RADIO") }, password: "secret-tres-secret"));
        created.Summary.Should().Contain("création").And.Contain("allow antenne.voir @RADIO").And.Contain("mot de passe modifié").And.NotContain("secret-tres-secret");
        var edited = await _users.ChangeAsync(new UserUpsertRequest("marc", "Marc", "autre-secret-tres-long", UserRole.Observer, false, null, false, new[] { new PermissionRuleDto(Perm.PigesEcouter, "RADIO", true) }));
        edited.Summary.Should().Contain("nom : « marc » → « Marc »").And.Contain("actif → désactivé").And.Contain("règles : 1 → 1")
            .And.Contain("ajoutées : deny piges.ecouter @RADIO").And.Contain("retirées : allow antenne.voir @RADIO").And.Contain("mot de passe modifié").And.NotContain("autre-secret");
        var flag = await _users.ChangeAsync(new UserUpsertRequest("marc", "Marc", null, UserRole.Observer, false, null, true, Array.Empty<PermissionRuleDto>()));
        flag.Summary.Should().Contain("super administrateur : non → oui");
    }
}

/// <summary>Il reste toujours au moins un super administrateur actif, y compris sous des requetes simultanees : le verrou des comptes les met en file.</summary>
public sealed class LastSuperAdminTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        using var db = Db();
        await db.Database.EnsureCreatedAsync();
    }

    public Task DisposeAsync() { _database.Dispose(); return Task.CompletedTask; }

    /// <summary>Partout deux super administrateurs, trois gestes simultanes qui les retireraient tous : le drapeau, la desactivation, la suppression. Il en reste exactement un.</summary>
    internal static async Task ExactlyOneSurvivesAsync(Func<RadioDbContext> db, Func<Task> beforeEach, int rounds)
    {
        for (int round = 0; round < rounds; round++)
        {
            await beforeEach();
            string a = "sa" + Guid.NewGuid().ToString("N")[..10], b = "sb" + Guid.NewGuid().ToString("N")[..10];
            var setup = new UserService(db);
            await setup.UpsertAsync(new UserUpsertRequest(a, a, "motdepasse-a", UserRole.Admin, true, null));
            await setup.UpsertAsync(new UserUpsertRequest(b, b, "motdepasse-b", UserRole.Admin, true, null));
            var empty = Array.Empty<PermissionRuleDto>();
            // Chacun depuis son propre service, comme deux processus.
            var acts = (round % 3) switch
            {
                0 => new Func<Task>[]
                {
                    () => new UserService(db).ChangeAsync(new UserUpsertRequest(a, a, null, UserRole.Observer, true, null, false, empty)),
                    () => new UserService(db).ChangeAsync(new UserUpsertRequest(b, b, null, UserRole.Observer, true, null, false, empty)),
                },
                1 => new Func<Task>[]
                {
                    () => new UserService(db).ChangeAsync(new UserUpsertRequest(a, a, null, UserRole.Admin, false, null, true, empty)),
                    () => new UserService(db).DeleteAsync(b),
                },
                _ => new Func<Task>[]
                {
                    () => new UserService(db).DeleteAsync(a),
                    () => new UserService(db).DeleteAsync(b),
                },
            };
            var outcomes = await Task.WhenAll(acts.Select(async act =>
            {
                try { await act(); return (Exception?)null; }
                catch (InvalidOperationException ex) { return ex; }
            }));
            using var check = db();
            int left = await check.Users.AsNoTracking().CountAsync(u => u.IsSuperAdmin && u.IsEnabled && (u.Username == a || u.Username == b));
            left.Should().Be(1, $"tour {round} : un seul geste passe");
            outcomes.Count(o => o is null).Should().Be(1, $"tour {round}");
            outcomes.Single(o => o is not null)!.Message.Should().Contain("dernier super administrateur");
        }
    }

    [Fact]
    public async Task Exactly_one_survives_simultaneous_requests_on_sqlite()
    {
        await ExactlyOneSurvivesAsync(Db, async () =>
        {
            using var db = Db();
            await db.Users.ExecuteDeleteAsync();
        }, rounds: 6);
    }

    [Fact]
    public async Task The_rule_only_blocks_the_last_one_a_disabled_one_does_not_count()
    {
        var users = new UserService(Db);
        var empty = Array.Empty<PermissionRuleDto>();
        await users.UpsertAsync(new UserUpsertRequest("a", "a", "motdepasse-a", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("b", "b", "motdepasse-b", UserRole.Admin, false, null));
        var off = () => users.ChangeAsync(new UserUpsertRequest("a", "a", null, UserRole.Admin, true, null, false, empty));
        await off.Should().ThrowAsync<InvalidOperationException>("b est désactivé : a est le dernier actif");
        var delete = () => users.DeleteAsync("a");
        await delete.Should().ThrowAsync<InvalidOperationException>();
        (await users.DeleteAsync("b")).Should().BeTrue("un super administrateur désactivé n'est pas le dernier actif");
        // Une base sans aucun super administrateur (migration : seulement des administrateurs limites) n'empeche rien : on peut en designer un.
        using (var db = Db()) await db.Users.ExecuteUpdateAsync(s => s.SetProperty(u => u.IsSuperAdmin, false));
        await users.ChangeAsync(new UserUpsertRequest("x", "x", "motdepasse-x", UserRole.Observer, true, null, false, empty));
        (await users.ChangeAsync(new UserUpsertRequest("x", "x", null, UserRole.Observer, true, null, true, empty))).User.IsSuperAdmin.Should().Be(true);
    }
}
