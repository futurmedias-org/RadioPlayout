using System.Diagnostics;
using System.Net;
using System.Net.Http;
using System.Text.Json;
using System.Text.RegularExpressions;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Client.Tests;

/// <summary>
/// Synchronisation des postes (contrat 1.14) de bout en bout contre un radio-server lance a part (ignore sans RADIO_LIVE_SERVER, comme
/// <see cref="LiveServerVoiceSlotTests"/>) : le poste ouvre son WebSocket et son flux de synchronisation (<see cref="StationSyncFeed"/>), puis
/// une categorie est creee par l'administration web (formulaire HTTP, jeton antiforgery), par l'API (POST S/categories) et, si
/// RADIO_LIVE_CLI donne la commande du serveur, par la ligne de commande (un autre processus : lecture periodique de la table) ; a chaque fois
/// le flux signale « categories » en quelques secondes et le vrai magasin du poste (<see cref="ApiMediaStore"/>) comme la Médiathèque
/// (<see cref="MediaBrowserViewModel.ReloadSilentlyAsync"/>) la voient, sans relancer. Enfin, WebSocket ignore : GET S/sync lu en secours.
/// <code>
/// $env:RADIO_LIVE_SERVER = "http://127.0.0.1:18080"; $env:RADIO_LIVE_STATION = "DEV"; $env:RADIO_LIVE_ADMIN = "…"; $env:RADIO_LIVE_ADMIN_PASSWORD = "…"
/// $env:RADIO_LIVE_CLI = "C:\…\radio-server.exe"   # facultatif, avec les memes RADIO_DB / RADIO_DB_PROVIDER que le serveur
/// dotnet test tests/Radio.Client.Tests --filter FullyQualifiedName~LiveServerSyncTests
/// </code>
/// </summary>
public sealed class LiveServerSyncTests
{
    private readonly ITestOutputHelper _out;
    public LiveServerSyncTests(ITestOutputHelper output) => _out = output;

    private static string Env(string name, string? fallback = null)
        => Environment.GetEnvironmentVariable(name) is { Length: > 0 } v ? v : fallback ?? throw new InvalidOperationException($"{name} manquant");

    /// <summary>Le WebSocket du vrai lien, vu comme coupe : seul GET S/sync parle au flux.</summary>
    private sealed class CutSource : ISyncSource
    {
        private readonly HttpStationLink _link;
        public CutSource(HttpStationLink link) => _link = link;
        public event Action<string, JsonElement>? EventReceived { add { } remove { } }
        public event Action<bool>? WebSocketChanged { add { } remove { } }
        public bool IsWebSocketConnected => false;
        public Task<SyncVersionsDto> GetSyncAsync(CancellationToken ct = default) => _link.GetSyncAsync(ct);
    }

    [LiveServerFact]
    public async Task Categories_created_by_the_web_administration_the_api_and_the_cli_reach_the_post_without_restarting()
    {
        var server = new Uri(Env("RADIO_LIVE_SERVER"));
        string code = Env("RADIO_LIVE_STATION", "DEV"), user = Env("RADIO_LIVE_ADMIN"), password = Env("RADIO_LIVE_ADMIN_PASSWORD");
        using var api = new ApiClient(server, TimeSpan.FromSeconds(30));
        var login = await api.LoginAsync(user, password, "essai-poste-sync");
        Version.Parse(login.ServerContract).Should().BeGreaterThanOrEqualTo(new Version(1, 14), "synchronisation : contrat 1.14 et plus");
        var station = login.Stations.Single(s => s.Code == code);
        await using var link = new HttpStationLink(api, station.Code);
        await using var feed = new StationSyncFeed(link);
        var changes = new List<(DateTime At, string[] Domains)>();
        feed.Changed += d => { lock (changes) changes.Add((DateTime.UtcNow, d.ToArray())); };
        link.StartWebSocket();
        feed.Start();
        var media = new ApiMediaStore(api, station.Code);
        var browser = new MediaBrowserViewModel(media, new ManualUiClock(), null, null, canEdit: true);
        await browser.InitializeAsync();
        (await Until(() => link.IsWebSocketConnected && feed.Known.Count == SyncDomains.All.Count, 10_000)).Should().BeTrue("WebSocket ouvert, versions de reference recues");
        _out.WriteLine("Versions de reference : " + string.Join(", ", feed.Known.Select(kv => $"{kv.Key}={kv.Value}")));
        string suffix = DateTime.UtcNow.ToString("HHmmss");

        async Task SeenAsync(string how, string categoryCode, Func<Task> create)
        {
            int before;
            lock (changes) before = changes.Count;
            var sw = Stopwatch.StartNew();
            await create();
            (await Until(() => { lock (changes) return changes.Skip(before).Any(c => c.Domains.Contains(SyncDomains.Categories)); }, 10_000))
                .Should().BeTrue($"le flux signale « categories » apres la creation par {how}");
            var latency = sw.Elapsed;
            (await media.CategoriesAsync()).Select(c => c.Code).Should().Contain(categoryCode, "le magasin du poste la voit");
            await browser.ReloadSilentlyAsync();
            browser.Nodes.Should().Contain(n => n.Dto.Label.StartsWith(categoryCode + " ·"), "la Médiathèque la montre dans son arbre");
            _out.WriteLine($"{how} : « categories » recu {latency.TotalMilliseconds:F0} ms apres la creation de {categoryCode}");
        }

        // 1. Administration web : connexion puis formulaire de la page Médiathèque, jeton antiforgery lu dans chaque page.
        await SeenAsync("l'administration web", "WEB" + suffix, async () =>
        {
            var cookies = new CookieContainer();
            using var web = new HttpClient(new HttpClientHandler { CookieContainer = cookies, AllowAutoRedirect = false }) { BaseAddress = server };
            async Task<HttpResponseMessage> PostForm(string page, string action, params (string, string)[] fields)
            {
                string html = await web.GetStringAsync(page);
                string token = Regex.Match(html, "<input[^>]*name=\"__af\"[^>]*value=\"([^\"]+)\"").Groups[1].Value;
                token.Should().NotBeEmpty($"{page} porte un jeton antiforgery");
                return await web.PostAsync(action, new FormUrlEncodedContent(fields.Select(f => new KeyValuePair<string, string>(f.Item1, f.Item2)).Append(new("__af", token))));
            }
            (await PostForm("/admin/login", "/admin/login", ("Username", user), ("Password", password))).StatusCode.Should().Be(HttpStatusCode.Redirect, "connexion a l'administration");
            var created = await PostForm($"/admin/mediatheque?station={code}", $"/admin/mediatheque?station={code}&handler=CreateCategory",
                ("CategoryCode", "WEB" + suffix), ("CategoryName", "Créée par l'administration"), ("CategoryKind", "Music"), ("CategoryColor", ""));
            created.StatusCode.Should().Be(HttpStatusCode.Redirect, await created.Content.ReadAsStringAsync());
        });

        // 2. API (un autre poste) : POST S/categories.
        await SeenAsync("l'API", "API" + suffix, async () =>
            await api.PostAsync<CategoryDto>($"/api/stations/{code}/categories", new CategoryCreateRequest("API" + suffix, "Créée par l'API", ItemKind.Jingle)));

        // 3. Ligne de commande (un autre processus, comme kubectl exec) : trouvee par la lecture periodique de la table.
        if (Environment.GetEnvironmentVariable("RADIO_LIVE_CLI") is { Length: > 0 } cli)
        {
            await SeenAsync("la ligne de commande", "CLI" + suffix, async () =>
            {
                var psi = new ProcessStartInfo(cli) { UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true, CreateNoWindow = true };
                foreach (var a in new[] { "category", "add", code, "CLI" + suffix, "Créée", "en", "ligne", "de", "commande" }) psi.ArgumentList.Add(a);
                using var p = Process.Start(psi)!;
                string output = await p.StandardOutput.ReadToEndAsync() + await p.StandardError.ReadToEndAsync();
                await p.WaitForExitAsync();
                p.ExitCode.Should().Be(0, output);
            });
        }
        else _out.WriteLine("RADIO_LIVE_CLI absent : etape ligne de commande sautee");

        // 4. WebSocket coupe : un second flux ne lit que GET S/sync, toutes les 500 ms ici (30 s dans le poste).
        await using (var cut = new StationSyncFeed(new CutSource(link), fallbackInterval: TimeSpan.FromMilliseconds(500)))
        {
            var cutChanges = new List<string[]>();
            cut.Changed += d => { lock (cutChanges) cutChanges.Add(d.ToArray()); };
            cut.Start();
            (await Until(() => cut.Known.Count == SyncDomains.All.Count, 5_000)).Should().BeTrue("versions de reference lues par GET S/sync");
            await api.PostAsync<CategoryDto>($"/api/stations/{code}/categories", new CategoryCreateRequest("CUT" + suffix, "Pendant la coupure"));
            (await Until(() => { lock (cutChanges) return cutChanges.Any(c => c.Contains(SyncDomains.Categories)); }, 5_000)).Should().BeTrue("GET S/sync rattrape le changement");
            cut.Polls.Should().BeGreaterThan(1);
        }
        lock (changes) _out.WriteLine($"{changes.Count} signalement(s) du flux : " + string.Join(" · ", changes.Select(c => string.Join("+", c.Domains))));
    }

    private static async Task<bool> Until(Func<bool> done, int ms)
    {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < ms) { if (done()) return true; await Task.Delay(50); }
        return done();
    }
}
