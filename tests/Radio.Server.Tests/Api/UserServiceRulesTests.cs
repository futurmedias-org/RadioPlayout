using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Regles de gestion des comptes (UserService, base SQLite de test, sans API ni ffmpeg) : jamais son propre compte (suppression,
/// retrogradation, desactivation), jamais le dernier administrateur actif ; un administrateur desactive ne compte pas ; la ligne de
/// commande (sans acteur) garde la regle du dernier administrateur.
/// </summary>
public sealed class UserServiceRulesTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private UserService _users = null!;

    public UserServiceRulesTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    public async Task InitializeAsync()
    {
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        _users = new UserService(Db);
        await _users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await _users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
    }

    public Task DisposeAsync() { _database.Dispose(); return Task.CompletedTask; }

    private static UserUpsertRequest Req(string user, UserRole role, bool enabled, string? password = null) => new(user, user, password, role, enabled, null);

    [Fact]
    public async Task Deleting_your_own_account_is_refused_and_the_last_admin_is_protected_even_without_an_actor()
    {
        var self = () => _users.DeleteAsync("admin", actor: "admin");
        (await self.Should().ThrowAsync<InvalidOperationException>()).WithMessage("Vous ne pouvez pas supprimer votre propre compte.");
        var selfOtherCase = () => _users.DeleteAsync("admin", actor: "ADMIN");
        await selfOtherCase.Should().ThrowAsync<InvalidOperationException>("la comparaison ignore la casse");
        var cli = () => _users.DeleteAsync("admin");
        (await cli.Should().ThrowAsync<InvalidOperationException>()).WithMessage("Impossible de supprimer le dernier super administrateur actif.");
        (await _users.DeleteAsync("julie", actor: "admin")).Should().BeTrue();
        (await _users.DeleteAsync("inconnu", actor: "admin")).Should().BeFalse();
    }

    [Fact]
    public async Task Demoting_or_disabling_the_last_enabled_admin_is_refused_for_everyone()
    {
        var demote = () => _users.UpsertAsync(Req("admin", UserRole.Host, true));
        (await demote.Should().ThrowAsync<InvalidOperationException>()).WithMessage("Impossible de retirer ce drapeau ou de désactiver le dernier super administrateur actif.");
        var disable = () => _users.UpsertAsync(Req("admin", UserRole.Admin, false), actor: "julie");
        await disable.Should().ThrowAsync<AccountPermissionException>("julie n'a pas le droit de modifier un compte");
        // Rester administrateur actif reste possible : nom, mot de passe.
        var kept = await _users.UpsertAsync(new UserUpsertRequest("admin", "Admin principal", "motdepasse9", UserRole.Admin, true, null), actor: "admin");
        kept.DisplayName.Should().Be("Admin principal");
        (await _users.CheckPasswordAsync("admin", "motdepasse9")).Should().NotBeNull();
    }

    [Fact]
    public async Task The_connected_admin_cannot_demote_or_disable_itself_but_another_admin_can_once_a_second_one_exists()
    {
        await _users.UpsertAsync(Req("admin2", UserRole.Admin, true, "motdepasse8"), actor: "admin");
        var self = () => _users.UpsertAsync(Req("admin", UserRole.Host, true), actor: "admin");
        (await self.Should().ThrowAsync<InvalidOperationException>()).WithMessage("Vous ne pouvez pas changer vos propres droits : demandez-le à un autre compte.");
        var selfDisable = () => _users.UpsertAsync(Req("admin", UserRole.Admin, false), actor: "admin");
        await selfDisable.Should().ThrowAsync<InvalidOperationException>();

        // admin2 retrograde admin : admin2 devient le dernier administrateur actif.
        (await _users.UpsertAsync(Req("admin", UserRole.Host, true), actor: "admin2")).Role.Should().Be(UserRole.Host);
        var last = () => _users.UpsertAsync(Req("admin2", UserRole.Admin, false));
        (await last.Should().ThrowAsync<InvalidOperationException>()).WithMessage("Impossible de retirer ce drapeau ou de désactiver le dernier super administrateur actif.");
        var lastDelete = () => _users.DeleteAsync("admin2");
        (await lastDelete.Should().ThrowAsync<InvalidOperationException>()).WithMessage("Impossible de supprimer le dernier super administrateur actif.");

        // Retour : admin redevient administrateur, admin2 peut partir.
        (await _users.UpsertAsync(Req("admin", UserRole.Admin, true), actor: "admin2")).Role.Should().Be(UserRole.Admin);
        (await _users.DeleteAsync("admin2", actor: "admin")).Should().BeTrue();
    }

    [Fact]
    public async Task A_disabled_admin_does_not_count_and_can_be_deleted_or_demoted()
    {
        await _users.UpsertAsync(Req("ancien", UserRole.Admin, false, "motdepasse7"), actor: "admin");
        (await _users.UpsertAsync(Req("ancien", UserRole.Observer, false), actor: "admin")).Role.Should().Be(UserRole.Observer, "un compte desactive se retrograde librement");
        await _users.UpsertAsync(Req("ancien", UserRole.Admin, false), actor: "admin");
        (await _users.DeleteAsync("ancien", actor: "admin")).Should().BeTrue("un administrateur desactive n'est pas le dernier administrateur actif");
        (await _users.ListAsync()).Select(u => u.Username).Should().BeEquivalentTo("admin", "julie");
    }
}
