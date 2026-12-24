using System.Reflection;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.AspNetCore.Routing;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Server.Tests.Security;

/// <summary>
/// Aucune route, aucune page, aucun formulaire sans decision d'acces explicite ; aucune decision ne repose encore sur un role. Enumere un vrai serveur, applications declarees comprises, puis les sources du serveur.
/// </summary>
public sealed class RouteDecisionTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly string _secret = Path.Combine(Path.GetTempPath(), "radio-decisions-" + Guid.NewGuid().ToString("N") + ".txt");
    private readonly ITestOutputHelper _out;
    private ApiServer _api = null!;

    public RouteDecisionTests(ITestOutputHelper output) => _out = output;

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        await File.WriteAllTextAsync(_secret, "secret-de-test-assez-long-pour-etre-lu");
        var oidc = new OidcOptions("https://radio.example.org", "radio.example.org", new[] { new OidcClient("wiki", "https://wiki.example.org/retour", _secret) });
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", Oidc: oidc), new ApiContext { Db = Db, VoiceTrackRoot = Path.GetTempPath(), ServerVersion = "test", MediaRoot = Path.GetTempPath() });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _database.Dispose();
        File.Delete(_secret);
    }

    [Fact]
    public void Every_route_has_an_explicit_decision_and_its_permissions_exist()
    {
        var endpoints = _api.AllEndpoints;
        endpoints.Should().NotBeEmpty();
        var missing = new List<string>();
        int routes = 0, pages = 0;
        foreach (var endpoint in endpoints)
        {
            bool isPage = endpoint.Metadata.GetMetadata<PageActionDescriptor>() is not null;
            var decision = endpoint.Metadata.GetMetadata<RouteDecision>();
            if (isPage) { pages++; continue; }
            routes++;
            if (decision is null) { missing.Add(endpoint.DisplayName ?? "?"); continue; }
            foreach (string permission in decision.Permissions) PermissionCatalog.Find(permission).Should().NotBeNull($"{endpoint.DisplayName} : {permission}");
            if (decision.Kind is RouteAccessKind.Public or RouteAccessKind.SignedIn or RouteAccessKind.InHandler or RouteAccessKind.OwnCredential)
                decision.Why.Should().NotBeNullOrWhiteSpace($"{endpoint.DisplayName} : une route sans droit dit pourquoi");
        }
        _out.WriteLine($"{routes} routes, {pages} pages");
        missing.Should().BeEmpty("chaque route déclare sa décision : " + string.Join(", ", missing));
        routes.Should().BeGreaterThan(150);
        pages.Should().BeGreaterThan(20);
    }

    [Fact]
    public void No_route_rests_on_a_role_policy()
    {
        foreach (var endpoint in _api.AllEndpoints)
            foreach (var data in endpoint.Metadata.GetOrderedMetadata<IAuthorizeData>())
            {
                (data.Roles ?? "").Should().BeEmpty($"{endpoint.DisplayName} : aucune décision par rôle");
                new[] { "observer", "host", "programmer", "admin" }.Should().NotContain(data.Policy ?? "", endpoint.DisplayName);
                if (data.Policy is { } policy) policy.Should().Be(AdminAuth.PolicySignedIn, $"{endpoint.DisplayName} : la seule politique dit qu'il faut une session");
            }
    }

    [Fact]
    public void Every_page_and_every_form_has_a_decision()
    {
        var pages = typeof(ApiServer).Assembly.GetTypes().Where(t => typeof(PageModel).IsAssignableFrom(t) && !t.IsAbstract).ToList();
        pages.Count.Should().BeGreaterThan(20);
        foreach (var page in pages)
        {
            var (need, signedIn, open) = PageAccessFilter.Decision(page, null);
            foreach (var handler in page.GetMethods(BindingFlags.Public | BindingFlags.Instance | BindingFlags.DeclaredOnly).Where(m => Regex.IsMatch(m.Name, "^On(Get|Post)")))
            {
                var d = PageAccessFilter.Decision(page, handler);
                (d.Need is not null || d.SignedIn || d.Public).Should().BeTrue($"{page.Name}.{handler.Name} n'a pas de décision");
                foreach (string p in d.Need?.AnyOf ?? Array.Empty<string>()) PermissionCatalog.Find(p).Should().NotBeNull($"{page.Name}.{handler.Name} : {p}");
            }
            (need is not null || signedIn || open).Should().BeTrue($"{page.Name} n'a pas de décision");
            // Tout formulaire qui ecrit, sur une page reservee, dit son droit : la lecture de la page ne suffit pas a l'ouvrir.
            if (need is not null && !OnlyReadsWithPageRight.Contains(page.Name))
                foreach (var post in page.GetMethods(BindingFlags.Public | BindingFlags.Instance | BindingFlags.DeclaredOnly).Where(m => m.Name.StartsWith("OnPost", StringComparison.Ordinal)))
                    post.GetCustomAttribute<NeedAttribute>().Should().NotBeNull($"{page.Name}.{post.Name} écrit : il dit son propre droit");
        }
    }

    /// <summary>Pages dont le droit de la page est deja celui d'ecrire : un seul geste, un seul droit.</summary>
    private static readonly HashSet<string> OnlyReadsWithPageRight = new() { "AlerteModel", "AlertesModel", "DiffusionModel", "PigesModel", "PigesS3Model", "PostesModel", "SortieModel", "VoiceTracksModel" };

    private static string SourceRoot()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "RadioPlayout.sln"))) dir = dir.Parent;
        dir.Should().NotBeNull();
        return Path.Combine(dir!.FullName, "src");
    }

    /// <summary>Seuls ces fichiers parlent encore d'anciens roles : le passage pour les postes anciens et le retour arriere, jamais une decision.</summary>
    private static readonly string[] MayNameOldRoles =
    {
        "Contracts", "SecurityEntities.cs", "IamAccounts.cs", "OidcOptions.cs", "OidcProvider.cs", "OidcEndpoints.cs", "UserService.cs",
        "Migrations", "Comptes.cshtml.cs", "Compte.cshtml.cs", "Program.cs",
    };

    [Fact]
    public void The_server_sources_no_longer_decide_by_role()
    {
        string root = SourceRoot();
        var files = Directory.EnumerateFiles(Path.Combine(root, "Server"), "*.*", SearchOption.AllDirectories)
            .Where(f => (f.EndsWith(".cs", StringComparison.Ordinal) || f.EndsWith(".cshtml", StringComparison.Ordinal)) && !f.Contains($"{Path.DirectorySeparatorChar}obj{Path.DirectorySeparatorChar}") && !f.Contains($"{Path.DirectorySeparatorChar}bin{Path.DirectorySeparatorChar}") && !f.Contains("Migrations"))
            .ToList();
        files.Count.Should().BeGreaterThan(100);
        var forbidden = new Regex(@"\bHasRole\b|\.Role\(\)|\bPolicyProgrammer\b|\bPolicyAdmin\b|\bPolicyServerAdmin\b|RequireAuthorization\(""(observer|host|programmer|admin)""\)|\bIsServerAdmin\b|\bIsProgrammer\b|\bIsAdmin\b|\bIsLimited\b|CanAccessStation", RegexOptions.Compiled);
        var oldRole = new Regex(@"\bUserRole\.\w+", RegexOptions.Compiled);
        var problems = new List<string>();
        foreach (string file in files)
        {
            int number = 0;
            foreach (string line in File.ReadLines(file))
            {
                number++;
                string code = line.TrimStart();
                if (code.StartsWith("///", StringComparison.Ordinal) || code.StartsWith("//", StringComparison.Ordinal)) continue;
                if (forbidden.IsMatch(line)) problems.Add($"{Path.GetFileName(file)}:{number} : {code}");
                if (oldRole.IsMatch(line) && !MayNameOldRoles.Any(file.Contains)) problems.Add($"{Path.GetFileName(file)}:{number} : {code}");
            }
        }
        problems.Should().BeEmpty(string.Join("\n", problems));
    }

    [Fact]
    public void No_role_word_is_left_on_the_screens_of_the_administration()
    {
        string pages = Path.Combine(SourceRoot(), "Server", "Radio.Server.Api", "Admin");
        var word = new Regex(@"\b(Observateur|Animateur|Programmateur|OBSERVATEUR|ANIMATEUR|PROGRAMMATEUR|observateur|animateur|programmateur|Rôle|rôle|RoleLabel)\b", RegexOptions.Compiled);
        var admin = new Regex(@"(?<![Ss]uper |SUPER )\b([Aa]dministrateurs?|ADMINISTRATEUR)\b", RegexOptions.Compiled);
        var problems = new List<string>();
        foreach (string file in Directory.EnumerateFiles(pages, "*.*", SearchOption.AllDirectories).Where(f => f.EndsWith(".cshtml", StringComparison.Ordinal) || f.EndsWith(".cs", StringComparison.Ordinal)))
        {
            int number = 0;
            foreach (string line in File.ReadLines(file))
            {
                number++;
                string code = line.TrimStart();
                if (code.StartsWith("///", StringComparison.Ordinal) || code.StartsWith("//", StringComparison.Ordinal)) continue;
                string text = code.Replace("role=\"", "", StringComparison.Ordinal);
                if (word.IsMatch(text) || (admin.IsMatch(text) && !text.Contains("Aucun droit d'administrateur", StringComparison.Ordinal))) problems.Add($"{Path.GetFileName(file)}:{number} : {code}");
            }
        }
        problems.Should().BeEmpty(string.Join("\n", problems));
    }
}
