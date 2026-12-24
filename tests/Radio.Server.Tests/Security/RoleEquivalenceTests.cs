using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Reflection;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.AspNetCore.Routing;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Radio.Server.Tests.Admin;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Server.Tests.Security;

/// <summary>
/// La promesse de la migration (ADR-0059) : chaque compte garde exactement ses droits, aucun gagne, aucun perdu. La reference est la table figee <see cref="OldRoleRoutes"/>, extraite du code d'avant.
/// Deux preuves : sur les decisions (toutes les routes, tous les anciens comptes, toutes les stations), et en conditions reelles, par HTTP, sur un vrai serveur : un 403 la ou l'ancien code refusait, jamais ailleurs.
/// </summary>
public sealed class RoleEquivalenceTests : IAsyncLifetime
{
    private const string Inside = "DEMO", Outside = "AUTRE";
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly ITestOutputHelper _out;
    private ApiServer _api = null!;
    private long _mediaInside, _mediaOutside;
    private readonly AirHolders _noHolders = new();

    public RoleEquivalenceTests(ITestOutputHelper output)
    {
        _options = _database.Options;
        _out = output;
    }

    private RadioDbContext Db() => new(_options);

    /// <summary>Les huit formes d'ancien compte : quatre roles, sans restriction ou limites a une station.</summary>
    private static readonly (string Name, UserRole Role, string[] Stations)[] Accounts =
    {
        ("observer", UserRole.Observer, Array.Empty<string>()), ("host", UserRole.Host, Array.Empty<string>()), ("programmer", UserRole.Programmer, Array.Empty<string>()), ("admin", UserRole.Admin, Array.Empty<string>()),
        ("observerdemo", UserRole.Observer, new[] { Inside }), ("hostdemo", UserRole.Host, new[] { Inside }), ("programmerdemo", UserRole.Programmer, new[] { Inside }), ("admindemo", UserRole.Admin, new[] { Inside }),
    };

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var demo = new Station { Code = Inside, Name = "Démonstration", TimeZone = "Europe/Paris" };
            var autre = new Station { Code = Outside, Name = "Autre", TimeZone = "Europe/Paris" };
            db.Stations.AddRange(demo, autre);
            await db.SaveChangesAsync();
            var m1 = new MediaItem { StationId = demo.Id, Title = "Dedans", Artist = "A", FilePath = "/m/1.mp3", FilePathHash = "h1", DurationMs = 1000 };
            var m2 = new MediaItem { StationId = autre.Id, Title = "Dehors", Artist = "A", FilePath = "/m/2.mp3", FilePathHash = "h2", DurationMs = 1000 };
            db.MediaItems.AddRange(m1, m2);
            await db.SaveChangesAsync();
            (_mediaInside, _mediaOutside) = (m1.Id, m2.Id);
        }
        var users = new UserService(Db);
        foreach (var (name, role, stations) in Accounts) await users.UpsertAsync(new UserUpsertRequest(name, name, "motdepasse-" + name, role, true, stations));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", LoginThrottle: new LoginThrottleOptions(MaxFailuresPerAccount: 1000, MaxFailuresPerAddress: 1000)),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(Path.GetTempPath(), "radio-eq-" + Guid.NewGuid().ToString("N")), ServerVersion = "test", MediaRoot = Path.GetTempPath() });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _database.Dispose();
    }

    private static AccountAccess AccessOf(UserRole role, string[] stations) => LegacyRoles.Access(role, stations);

    private static string Pattern(RouteEndpoint e) => "/" + (e.RoutePattern.RawText ?? "").Trim('/');

    private List<(string Method, string Path, RouteDecision Decision)> ApiRoutes()
    {
        var routes = new List<(string, string, RouteDecision)>();
        foreach (var e in _api.AllEndpoints.OfType<RouteEndpoint>())
        {
            if (e.Metadata.GetMetadata<RouteDecision>() is not { } decision) continue;
            string path = Pattern(e);
            var methods = e.Metadata.GetMetadata<HttpMethodMetadata>()?.HttpMethods ?? new[] { "ANY" };
            foreach (string method in methods) routes.Add((method, path, decision));
        }
        return routes;
    }

    /// <summary>Le jugement de l'ancien code pour ce compte, cette route et cette station.</summary>
    private static bool OldAllows(OldRoute route, UserRole role, string[] limited, string station)
    {
        if (route.Min == OldRole.Public) return true;
        if ((int)role + 1 < (int)route.Min) return false; // OldRole.Observer = 1, UserRole.Observer = 0
        if (route.UnrestrictedOnly && limited.Length > 0) return false;
        bool stationBound = route.Scope is OldScope.Station or OldScope.MediaStation or OldScope.QueryStation;
        return !stationBound || limited.Length == 0 || limited.Contains(station, StringComparer.OrdinalIgnoreCase);
    }

    /// <summary>La nouvelle decision, pour ce compte et cette station : barriere, puis ce que le gestionnaire verifie sur la station quand la route ne la nomme pas.</summary>
    private bool NewAllows(RouteDecision decision, AccountAccess access, string station)
    {
        if (decision.Kind is RouteAccessKind.OnAnyStation or RouteAccessKind.InHandler && decision.Permissions.Count > 0)
            return decision.Permissions.Any(p => PermissionCatalog.Find(p)?.Scope == PermissionScope.Server ? access.Can(p) : access.Can(p, station));
        return AccessGate.Allows(decision, access, _noHolders, "x", decision.Kind == RouteAccessKind.OnStation ? station : null);
    }

    [Fact]
    public void Every_old_route_still_exists_and_nothing_new_appeared_outside_the_declared_list()
    {
        var now = ApiRoutes().Where(r => r.Decision.Kind != RouteAccessKind.OwnCredential || r.Path.StartsWith("/api/stations/{code}/ui", StringComparison.Ordinal)).Select(r => $"{r.Method} {r.Path}").ToHashSet();
        foreach (var old in OldRoleRoutes.All) now.Should().Contain($"{old.Method} {old.Path}", "aucune route n'a disparu");
        var known = OldRoleRoutes.All.Select(o => $"{o.Method} {o.Path}").ToHashSet();
        var added = now.Except(known).Where(r => r.Contains("/api/", StringComparison.Ordinal)).OrderBy(r => r, StringComparer.Ordinal).ToList();
        // Le mandataire Stereo Tool a son propre justificatif, voir les tests de cette route.
        added.Where(r => !r.Contains("/ui/stereotool", StringComparison.Ordinal)).Should().BeEmpty("une route nouvelle doit entrer dans la table figée avec une raison");
    }

    [Fact]
    public void On_decisions_no_right_is_gained_and_none_is_lost_on_any_route_for_any_old_account()
    {
        var routes = ApiRoutes();
        int compared = 0;
        var differences = new List<string>();
        foreach (var old in OldRoleRoutes.All)
        {
            var decision = routes.Single(r => r.Method == old.Method && r.Path == old.Path).Decision;
            foreach (var (name, role, stations) in Accounts)
            {
                var access = AccessOf(role, stations);
                foreach (string station in new[] { Inside, Outside })
                {
                    compared++;
                    // Liste filtree par station (GET /api/hosting) : la route s'ouvre des qu'une station est dans les droits, le filtre est juge plus bas.
                    bool before = OldAllows(old, role, stations, station), after = old.Scope == OldScope.VisibleStations ? AccessGate.Allows(decision, access, _noHolders, "x", null) : NewAllows(decision, access, station);
                    if (before != after) differences.Add($"{old.Method} {old.Path} pour {name} sur {station} : avant {(before ? "ouvert" : "refusé")}, après {(after ? "ouvert" : "refusé")}");
                }
            }
        }
        _out.WriteLine($"{OldRoleRoutes.All.Count} routes, {compared} comparaisons, {differences.Count} différences");
        differences.Should().BeEmpty(string.Join("\n", differences));
        compared.Should().Be(OldRoleRoutes.All.Count * Accounts.Length * 2);
    }

    [Fact]
    public void Decisions_of_a_kind_the_route_table_cannot_see_keep_the_old_role_too()
    {
        foreach (var (_, role, stations) in Accounts)
        {
            var a = AccessOf(role, stations);
            bool inside = stations.Length == 0 || stations.Contains(Inside);
            // Commandes d'antenne, une par une.
            foreach (string kind in Perm.AirCommands)
                a.Can(Perm.ForAirCommand(kind), Inside).Should().Be(inside && role >= (OldRoleRoutes.ProgrammerCommands.Contains(kind) ? UserRole.Programmer : UserRole.Host), $"{role} {kind}");
            // Prise forcee : administrateur ; prise simple : animateur.
            a.Can(Perm.AntenneForcer, Inside).Should().Be(inside && role == UserRole.Admin);
            a.Can(Perm.AntenneStudio, Inside).Should().Be(inside && role >= UserRole.Host);
            // Piges : ecouter et telecharger, comme avant une seule route, a l'animateur.
            a.Can(Perm.PigesEcouter, Inside).Should().Be(inside && role >= UserRole.Host);
            a.Can(Perm.PigesTelecharger, Inside).Should().Be(inside && role >= UserRole.Host);
            // Modifier une station : renommer et arreter, deux droits, a l'administrateur.
            a.Can(Perm.StationsModifier, Inside).Should().Be(inside && role == UserRole.Admin);
            a.Can(Perm.StationsActiver, Inside).Should().Be(inside && role == UserRole.Admin);
            // Interface web de Stereo Tool, et authentification externe : administrateur sur la station ; publiee pour plusieurs stations : sans restriction.
            a.Can(Perm.TraitementRegler, Inside).Should().Be(inside && role == UserRole.Admin);
            a.CanEverywhere(Perm.TraitementRegler).Should().Be(role == UserRole.Admin && stations.Length == 0);
            // Applications declarees : tout ancien compte les ouvrait.
            a.Can(Perm.Application("wiki")).Should().BeTrue();
        }
    }

    /// <summary>Ce qu'un poste enverrait a ce chemin : les valeurs des parametres, et un corps valide pour les routes dont le gestionnaire decide lui-meme.</summary>
    private (string Url, object? Body) Request(OldRoute route, string station)
    {
        string url = route.Path.Replace("{code}", station).Replace("{name}", "zzz").Replace("{kind}", "Rest").Replace("{key}", "cle").Replace("{hour:int}", "3").Replace("{date}", "2026-01-01")
            .Replace("{hour}", "2026-01-01T00:00:00Z").Replace("{id:int}", "999999")
            .Replace("{listId:int}", "999999").Replace("{entryId:long}", "999999");
        url = route.Path.StartsWith("/api/media/", StringComparison.Ordinal) ? url.Replace("{id:long}", (station == Inside ? _mediaInside : _mediaOutside).ToString()) : url.Replace("{id:long}", "999999");
        if (route.Scope == OldScope.QueryStation) url += "?station=" + station;
        object? body = (route.Method, route.Path) switch
        {
            ("POST", "/api/stations/{code}/heartbeat") => new HeartbeatRequest(1, "poste", "Poste", false, null, ContractVersion.Major),
            ("POST", "/api/stations/{code}/control/release") => new Endpoints.ControlRelease("poste", Guid.NewGuid()),
            ("POST", "/api/stations/{code}/control/request") => new Endpoints.ControlRequest("poste", "Poste", false),
            ("POST", "/api/stations/{code}/air/commands") => new AirCommandDto("PlayNext"),
            ("PUT", "/api/media/{id:long}") or ("PUT", "/api/media/{id:long}/cues") => new { },
            _ => null,
        };
        return (url, body);
    }

    private async Task<HttpClient> ClientAsync(string name)
    {
        var api = new ApiClient(_api.BaseAddress);
        await api.LoginAsync(name, "motdepasse-" + name, "test");
        var http = new HttpClient { BaseAddress = _api.BaseAddress };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", api.Token);
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        return http;
    }

    /// <summary>
    /// En conditions reelles : un vrai serveur, de vrais jetons, toutes les routes pour les huit formes de compte, sur la station du compte et sur l'autre. Corps vide : la route repond 400 ou 415 au gestionnaire, mais le droit est juge avant.
    /// </summary>
    [Fact]
    public async Task Over_http_a_403_comes_exactly_where_the_old_code_refused()
    {
        var differences = new List<string>();
        int calls = 0;
        foreach (var (name, role, stations) in Accounts)
        {
            using var http = await ClientAsync(name);
            foreach (var route in OldRoleRoutes.All.Where(r => r.Min != OldRole.Public))
            {
                foreach (string station in new[] { Inside, Outside })
                {
                    // Sans station dans la route : une seule fois.
                    if (station == Outside && route.Scope is OldScope.None or OldScope.VisibleStations) continue;
                    var (url, body) = Request(route, station);
                    using var message = new HttpRequestMessage(new HttpMethod(route.Method), url);
                    if (body is not null) message.Content = JsonContent.Create(body, body.GetType());
                    using var response = await http.SendAsync(message);
                    calls++;
                    bool refused = response.StatusCode == HttpStatusCode.Forbidden;
                    bool wanted = !OldAllows(route, role, stations, station);
                    if (refused != wanted) differences.Add($"{route.Method} {url} pour {name} : HTTP {(int)response.StatusCode}, attendu {(wanted ? "403" : "autre que 403")}");
                    if (refused)
                    {
                        var error = await response.Content.ReadFromJsonAsync<ApiErrorDto>();
                        error!.Code.Should().Be(ApiErrorCodes.PermissionDenied, $"{route.Method} {url}");
                        error.Permission.Should().NotBeNullOrEmpty();
                        PermissionCatalog.Find(error.Permission!).Should().NotBeNull();
                    }
                }
            }
        }
        _out.WriteLine($"{calls} appels, {differences.Count} différences");
        differences.Should().BeEmpty(string.Join("\n", differences));
    }

    [Fact]
    public async Task Over_http_commands_and_the_forced_take_keep_their_old_role()
    {
        foreach (var (name, role, stations) in Accounts.Where(a => a.Stations.Length == 0))
        {
            using var http = await ClientAsync(name);
            foreach (string kind in Perm.AirCommands)
            {
                using var r = await http.PostAsJsonAsync($"/api/stations/{Inside}/air/commands", new AirCommandDto(kind));
                bool allowed = role >= (OldRoleRoutes.ProgrammerCommands.Contains(kind) ? UserRole.Programmer : UserRole.Host);
                (r.StatusCode == HttpStatusCode.Forbidden).Should().Be(!allowed, $"{name} {kind} : {(int)r.StatusCode}");
            }
            using var force = await http.PostAsJsonAsync($"/api/stations/{Inside}/control/request", new Endpoints.ControlRequest("poste", "Poste", true));
            (force.StatusCode == HttpStatusCode.Forbidden).Should().Be(role != UserRole.Admin, $"{name} prise forcée");
            using var take = await http.PostAsJsonAsync($"/api/stations/{Inside}/control/request", new Endpoints.ControlRequest("poste", "Poste", false));
            (take.StatusCode == HttpStatusCode.Forbidden).Should().Be(role < UserRole.Host, $"{name} prise d'antenne");
            using var download = await http.GetAsync($"/api/stations/{Inside}/airchecks/2026-01-01/3");
            (download.StatusCode == HttpStatusCode.Forbidden).Should().Be(role < UserRole.Host);
            using var listen = await http.GetAsync($"/api/stations/{Inside}/airchecks/2026-01-01/3?ecoute=true");
            (listen.StatusCode == HttpStatusCode.Forbidden).Should().Be(role < UserRole.Host);
        }
    }

    private static OldPage PolicyOf(Type page, MethodInfo? handler)
        => handler is not null && OldRoleRoutes.PageHandlers.TryGetValue($"{page.Name}.{handler.Name}", out var special) ? special : OldRoleRoutes.Pages[page.Name];

    private static bool OldPageAllows(OldPage policy, UserRole role, string[] stations) => policy switch
    {
        OldPage.Public or OldPage.SignedIn => true,
        OldPage.Programmer => role >= UserRole.Programmer,
        OldPage.Admin => role == UserRole.Admin,
        OldPage.ServerAdmin => role == UserRole.Admin && stations.Length == 0,
        _ => false,
    };

    [Fact]
    public void Every_page_and_every_form_keeps_its_old_policy_for_every_old_account()
    {
        var pages = typeof(ApiServer).Assembly.GetTypes().Where(t => typeof(PageModel).IsAssignableFrom(t) && !t.IsAbstract).ToList();
        pages.Should().NotBeEmpty();
        var differences = new List<string>();
        int compared = 0;
        foreach (var page in pages)
        {
            var handlers = page.GetMethods(BindingFlags.Public | BindingFlags.Instance | BindingFlags.DeclaredOnly).Where(m => Regex.IsMatch(m.Name, "^On(Get|Post)")).Cast<MethodInfo?>().Append(null);
            foreach (var handler in handlers)
            {
                var (need, signedIn, open) = PageAccessFilter.Decision(page, handler);
                foreach (var (name, role, stations) in Accounts)
                {
                    compared++;
                    bool after = open || signedIn || need!.AnyOf.Any(AccessOf(role, stations).CanAnywhere);
                    bool before = OldPageAllows(PolicyOf(page, handler), role, stations);
                    if (before != after) differences.Add($"{page.Name}.{handler?.Name ?? "(page)"} pour {name} : avant {before}, après {after}");
                }
            }
        }
        _out.WriteLine($"{pages.Count} pages, {compared} comparaisons");
        differences.Should().BeEmpty(string.Join("\n", differences));
    }

    [Fact]
    public async Task Over_http_every_page_opens_for_exactly_the_old_accounts()
    {
        var differences = new List<string>();
        foreach (var (name, role, stations) in Accounts)
        {
            using var b = new AdminBrowser(_api.BaseAddress);
            (await b.LoginAsync(name, "motdepasse-" + name)).StatusCode.Should().Be(HttpStatusCode.Redirect, name);
            foreach (var (pageName, url) in OldRoleRoutes.PageUrls)
            {
                var r = await b.GetAsync(url);
                bool refused = r.Headers.Location?.OriginalString.StartsWith(PageAccessFilter.RefusalPath, StringComparison.Ordinal) == true;
                bool wanted = !OldPageAllows(OldRoleRoutes.Pages[pageName], role, stations);
                if (refused != wanted) differences.Add($"{url} pour {name} : HTTP {(int)r.StatusCode} {r.Headers.Location}, attendu {(wanted ? "refus" : "ouverture")}");
            }
            // Une page de station, sur une station hors de ses droits.
            if (stations.Length > 0 && role == UserRole.Admin)
                (await b.GetAsync($"/admin/diffusion?station={Outside}")).Headers.Location!.OriginalString.Should().StartWith(PageAccessFilter.RefusalPath);
        }
        differences.Should().BeEmpty(string.Join("\n", differences));
    }

    [Fact]
    public async Task A_station_appears_for_exactly_the_old_accounts()
    {
        foreach (var (name, _, stations) in Accounts)
        {
            using var http = await ClientAsync(name);
            var seen = (await http.GetFromJsonAsync<List<StationSummaryDto>>("/api/stations"))!.Select(s => s.Code).ToList();
            seen.Should().BeEquivalentTo(stations.Length == 0 ? new[] { Inside, Outside } : stations, name);
        }
    }
}
