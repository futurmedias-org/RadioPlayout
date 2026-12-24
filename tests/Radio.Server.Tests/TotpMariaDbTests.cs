using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// La double authentification sur le fournisseur de production (ADR-0056, ignore sans MariaDB) : la migration cree les tables, le secret reste chiffre, l'anti-rejeu et l'usage unique des
/// codes de secours tiennent sous des requetes simultanees (mises a jour conditionnelles de MariaDB), la suppression d'un compte efface tout, une lecture en lecture seule des comptes
/// (garde du secours) passe.
/// </summary>
[Collection("mariadb")]
public sealed class TotpMariaDbTests
{
    private readonly MariaDbFixture _fx;
    private DateTime _now = new(2026, 11, 6, 12, 0, 10, DateTimeKind.Utc);

    public TotpMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!));

    private TotpService Service(string secret = "secret-de-test-totp-mariadb-assez-long")
        => new(Db, new TokenService(System.Text.Encoding.UTF8.GetBytes(secret)), Radio.Server.Core.Security.ServerSecretBox.FromKey(new byte[32]), true, new LoginThrottle(new LoginThrottleOptions(MaxFailuresPerAccount: 100, MaxFailuresPerAddress: 1000)), new AuditService(Db), utcNow: () => _now);

    private async Task<UserRow> NewUserAsync()
    {
        string name = "totp" + Guid.NewGuid().ToString("N")[..10];
        await new UserService(Db).UpsertAsync(new UserUpsertRequest(name, name, "motdepasse1", UserRole.Host, true, null));
        using var db = Db();
        return await db.Users.AsNoTracking().SingleAsync(u => u.Username == name);
    }

    [SkippableFact]
    public async Task The_migration_creates_the_tables_and_the_whole_flow_works_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        var totp = Service();
        var user = await NewUserAsync();
        (await totp.NextStepAsync(user)).Should().Be(TotpStep.Enroll);

        var challenge = totp.ReadChallenge(totp.IssueChallenge(user, TotpStep.Enroll), TotpStep.Enroll)!;
        var enrollment = (await totp.BeginEnrollmentAsync(user, challenge))!;
        var secret = Totp.FromBase32(enrollment.Secret);
        using (var db = Db())
        {
            var row = await db.UserTotp.AsNoTracking().SingleAsync(t => t.UserId == user.Id);
            row.SecretProtected.Should().NotContain(enrollment.Secret);
            row.ConfirmedAtUtc.Should().BeNull();
        }
        (await totp.NextStepAsync(user)).Should().Be(TotpStep.Enroll, "pas effectif avant le premier code");

        var confirmed = await totp.ConfirmEnrollmentAsync(user, challenge, Totp.Code(secret, Totp.StepAt(_now)), "test", null);
        confirmed.Outcome.Should().Be(TotpOutcome.Accepted);
        confirmed.RecoveryCodes.Should().HaveCount(RecoveryCodes.Count);
        (await totp.NextStepAsync(user)).Should().Be(TotpStep.Verify);

        // Meme code : anti-rejeu. Code suivant : accepte.
        (await totp.VerifyAsync(user, Totp.Code(secret, Totp.StepAt(_now)), "test", null)).Outcome.Should().Be(TotpOutcome.Replayed);
        _now = _now.AddSeconds(Totp.PeriodSeconds);
        (await totp.VerifyAsync(user, Totp.Code(secret, Totp.StepAt(_now)), "test", null)).Outcome.Should().Be(TotpOutcome.Accepted);

        // Dates relues en UTC, etat par compte.
        var state = (await new UserService(Db).TotpStatesAsync())[user.Id];
        state.Confirmed.Should().BeTrue();
        state.RecoveryCodesLeft.Should().Be(RecoveryCodes.Count);

        // Le secours lit les comptes sous sa garde sans rien changer ; il ne touche jamais aux tables du second facteur.
        var readOnly = RadioDbReadOnly.Build(DbProvider.MariaDb, _fx.ConnectionString!);
        using (var ro = new RadioDbContext(readOnly)) (await ro.Users.AsNoTracking().AnyAsync(u => u.Id == user.Id)).Should().BeTrue();

        // La suppression du compte efface tout (cle etrangere en cascade).
        (await new UserService(Db).DeleteAsync(user.Username)).Should().BeTrue();
        using (var db = Db())
        {
            (await db.UserTotp.AnyAsync(t => t.UserId == user.Id)).Should().BeFalse();
            (await db.UserRecoveryCodes.AnyAsync(r => r.UserId == user.Id)).Should().BeFalse();
        }
    }

    [SkippableFact]
    public async Task Simultaneous_requests_on_two_services_accept_a_code_and_a_recovery_code_once()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        // Deux services : deux instances du serveur sur la meme base.
        var first = Service();
        var second = Service();
        var user = await NewUserAsync();
        var challenge = first.ReadChallenge(first.IssueChallenge(user, TotpStep.Enroll), TotpStep.Enroll)!;
        var secret = Totp.FromBase32((await first.BeginEnrollmentAsync(user, challenge))!.Secret);
        var confirmed = await first.ConfirmEnrollmentAsync(user, challenge, Totp.Code(secret, Totp.StepAt(_now)), "test", null);
        var recovery = confirmed.RecoveryCodes!;
        _now = _now.AddSeconds(Totp.PeriodSeconds);

        string code = Totp.Code(secret, Totp.StepAt(_now));
        var results = await Task.WhenAll(Enumerable.Range(0, 8).Select(i => (i % 2 == 0 ? first : second).VerifyAsync(user, code, "test", null)));
        results.Count(r => r.Ok).Should().Be(1);
        results.Count(r => r.Outcome == TotpOutcome.Replayed).Should().Be(7);

        var withRecovery = await Task.WhenAll(Enumerable.Range(0, 8).Select(i => (i % 2 == 0 ? first : second).VerifyAsync(user, recovery[0], "test", null)));
        withRecovery.Count(r => r.Outcome == TotpOutcome.AcceptedRecovery).Should().Be(1);
        using var db2 = Db();
        (await db2.UserRecoveryCodes.CountAsync(r => r.UserId == user.Id && r.UsedAtUtc != null)).Should().Be(1);
        await new UserService(Db).DeleteAsync(user.Username);
    }
}
