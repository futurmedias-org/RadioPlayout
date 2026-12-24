using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// POST /api/auth/refresh (contrat 1.3, ADR-0016 complement du 2026-09-26) sur une API reelle sans station tenue (pas de ffmpeg requis) :
/// jeton neuf avec le role et les stations relus en base, compte desactive ou supprime refuse (401 « compte désactivé »), jeton expire
/// jamais renouvele, une ligne d'audit par renouvellement.
/// </summary>
public sealed class TokenRefreshApiTests : IAsyncLifetime
{
    private const string Secret = "secret-de-test-renouvellement-assez-long";
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private ApiServer? _api;

    public TokenRefreshApiTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.AddRange(new Station { Code = "RADIO", Name = "Ma radio" }, new Station { Code = "AUTRE", Name = "Autre radio" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, Secret), new ApiContext { Db = Db, VoiceTrackRoot = Path.GetTempPath(), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var c = new ApiClient(_api!.BaseAddress);
        await c.LoginAsync(user, password, "poste-test");
        return c;
    }

    private async Task<List<AuditRow>> AuditAsync(string action)
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action == action).OrderBy(a => a.Id).ToListAsync();
    }

    [Fact]
    public async Task Refresh_issues_a_fresh_token_with_role_and_stations_read_again_from_the_database()
    {
        using var julie = await LoginAsync("julie", "motdepasse2");
        string first = julie.Token!;
        julie.User!.Role.Should().Be(UserRole.Host);
        julie.Stations.Select(s => s.Code).Should().Equal("RADIO");
        julie.ExpiresUtc.Should().BeCloseTo(DateTime.UtcNow.AddHours(12), TimeSpan.FromMinutes(1), "durée par défaut de 12 h");
        julie.IssuedUtc.Should().BeCloseTo(DateTime.UtcNow, TimeSpan.FromMinutes(1), "iat lu dans le jeton");

        // L'administrateur promeut julie et lui ouvre toutes les stations : le jeton suivant le porte, sans reconnexion.
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("julie", "Julie Martin", null, UserRole.Programmer, true, null));
        var renewed = new List<(string Token, DateTime Expires)>();
        julie.TokenRenewed += (t, e) => renewed.Add((t, e));

        var response = await julie.RefreshAsync();

        response.Token.Should().NotBe(first);
        response.ServerContract.Should().Be(ContractVersion.Full);
        response.User.Role.Should().Be(UserRole.Programmer);
        response.User.DisplayName.Should().Be("Julie Martin");
        response.Stations.Select(s => s.Code).Should().BeEquivalentTo(new[] { "AUTRE", "RADIO" });
        julie.Token.Should().Be(response.Token);
        julie.User!.Role.Should().Be(UserRole.Programmer);
        julie.Stations.Should().HaveCount(2);
        julie.ExpiresUtc.Should().Be(response.ExpiresUtc);
        renewed.Should().ContainSingle().Which.Token.Should().Be(response.Token);

        // Le jeton neuf est valide (verifie avec le meme secret que le serveur) ; les droits ne se lisent jamais dedans.
        var tokens = await TokenService.CreateAsync(Db, Secret);
        var principal = tokens.Validate(response.Token) ?? throw new InvalidOperationException("jeton neuf refuse par le secret du serveur");
        principal.UserName().Should().Be("julie");
        // Et il sert tout de suite aux appels suivants (en-tete du client mis a jour).
        (await julie.GetAsync<List<StationSummaryDto>>("/api/stations")).Select(s => s.Code).Should().Contain("AUTRE");
    }

    [Fact]
    public async Task Refresh_is_refused_for_a_disabled_or_deleted_account_and_the_session_expires_once()
    {
        using var julie = await LoginAsync("julie", "motdepasse2");
        int expired = 0;
        julie.SessionExpired += () => expired++;
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("julie", "Julie", null, UserRole.Host, false, new[] { "RADIO" }));

        var act = () => julie.RefreshAsync();
        var ex = (await act.Should().ThrowAsync<ApiException>()).Which;
        ex.Status.Should().Be(HttpStatusCode.Unauthorized);
        ex.Error!.Error.Should().Be("compte désactivé");
        ex.IsSessionExpired.Should().BeTrue();
        julie.IsSessionExpired.Should().BeTrue();
        expired.Should().Be(1);
        // Session expiree : plus rien ne part, plus d'evenement.
        var again = () => julie.GetAsync<List<StationSummaryDto>>("/api/stations");
        (await again.Should().ThrowAsync<ApiException>()).Which.IsSessionExpired.Should().BeTrue();
        expired.Should().Be(1);

        using var visitor = await LoginAsync("visiteur", "motdepasse3");
        (await new UserService(Db).DeleteAsync("visiteur")).Should().BeTrue();
        var deleted = () => visitor.RefreshAsync();
        (await deleted.Should().ThrowAsync<ApiException>()).Which.Error!.Error.Should().Be("compte désactivé");
    }

    [Fact]
    public async Task An_expired_token_is_never_renewed()
    {
        // Jeton signe avec le secret du serveur mais deja expire (duree de vie negative).
        var tokens = await TokenService.CreateAsync(Db, Secret, TimeSpan.FromSeconds(-30));
        UserRow row;
        using (var db = Db()) row = await db.Users.AsNoTracking().SingleAsync(u => u.Username == "julie");
        string expiredToken = tokens.Issue(row, out var exp);
        exp.Should().BeBefore(DateTime.UtcNow);

        using var raw = new HttpClient { BaseAddress = _api!.BaseAddress };
        raw.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        raw.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", expiredToken);
        var refused = await raw.PostAsync("/api/auth/refresh", null);
        refused.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await refused.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json))!.Error.Should().Be("non authentifié");

        // Sans jeton non plus.
        raw.DefaultRequestHeaders.Authorization = null;
        (await raw.PostAsync("/api/auth/refresh", null)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await AuditAsync("refresh")).Should().BeEmpty("un jeton refuse par le schema Bearer n'atteint pas le point d'entree");
    }

    [Fact]
    public async Task Each_renewal_writes_one_audit_line_and_a_refusal_one_failed_line()
    {
        using var julie = await LoginAsync("julie", "motdepasse2");
        await julie.RefreshAsync();
        await julie.RefreshAsync();
        var lines = await AuditAsync("refresh");
        lines.Should().HaveCount(2).And.OnlyContain(a => a.User == "julie" && a.Success && a.Details!.StartsWith("jeton renouvelé jusqu'au "));
        lines.Should().OnlyContain(a => !string.IsNullOrEmpty(a.RemoteAddress), "adresse du poste notee");

        await new UserService(Db).UpsertAsync(new UserUpsertRequest("julie", "Julie", null, UserRole.Host, false, new[] { "RADIO" }));
        var act = () => julie.RefreshAsync();
        await act.Should().ThrowAsync<ApiException>();
        // Session expiree cote poste : un second essai ne part pas, donc pas de seconde ligne de refus.
        await act.Should().ThrowAsync<ApiException>();
        lines = await AuditAsync("refresh");
        lines.Should().HaveCount(3);
        lines[^1].Success.Should().BeFalse();
        lines[^1].Details.Should().Be("compte désactivé");
    }
}
