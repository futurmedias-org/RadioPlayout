using System.Net;
using System.Security.Cryptography;
using System.Text;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Updates;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Page « Postes » de l'administration web et flux sous /updates/ (ADR-0055), Kestrel reel : la version servie et le lien de son installateur, ce qui retient une version plus recente,
/// reserve a l'administrateur de tout le serveur, et ce que le flux montre ou non d'une reprise en cours.
/// </summary>
public sealed class PostesAdminPageTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-admin-postes-" + Guid.NewGuid().ToString("N"));
    private string Feed => Path.Combine(_root, "updates");
    private readonly SourceStub _source = new();
    private PosteFeedMirror? _mirror;
    private ApiServer? _api;

    private sealed class SourceStub : HttpMessageHandler
    {
        public readonly Dictionary<string, byte[]> Files = new(StringComparer.Ordinal);
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
            => Task.FromResult(Files.TryGetValue(Path.GetFileName(request.RequestUri!.AbsolutePath), out var body)
                ? new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(body) }
                : new HttpResponseMessage(HttpStatusCode.NotFound));
    }

    private RadioDbContext Db() => _database.Db();

    public async Task InitializeAsync()
    {
        Directory.CreateDirectory(Feed);
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse3", UserRole.Programmer, true, null));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse4", UserRole.Host, true, null));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse5", UserRole.Observer, true, null));
    }

    private async Task StartAsync(bool withSource)
    {
        _mirror = withSource
            ? new PosteFeedMirror(new PosteFeedMirrorOptions(new Uri("https://source.exemple/feed/"), Feed, Channels: new[] { "win" }, Contract: (1, 19), Handler: _source))
            : null;
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", UpdatesRoot = Feed, PosteFeed = _mirror });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_mirror is not null) await _mirror.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private void Publish(string version, int minor)
    {
        byte[] setup = Encoding.UTF8.GetBytes("installateur " + version), releases = Encoding.UTF8.GetBytes("{\"Assets\":[]}");
        _source.Files["RadioPlayoutPoste-win-Setup.exe"] = setup;
        _source.Files["releases.win.json"] = releases;
        _source.Files["poste.win.json"] = Encoding.UTF8.GetBytes($"{{\"channel\":\"win\",\"version\":\"{version}\",\"commit\":\"abc1234\",\"contractMajor\":1,\"contractMinor\":{minor},\"files\":[" +
            $"{{\"name\":\"RadioPlayoutPoste-win-Setup.exe\",\"size\":{setup.Length},\"sha256\":\"{Convert.ToHexString(SHA256.HashData(setup))}\"}}," +
            $"{{\"name\":\"releases.win.json\",\"size\":{releases.Length},\"sha256\":\"{Convert.ToHexString(SHA256.HashData(releases))}\"}}]}}");
    }

    private async Task<AdminBrowser> SignedInAsync(string user, string password)
    {
        var b = new AdminBrowser(_api!.BaseAddress);
        (await b.LoginAsync(user, password)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        return b;
    }

    [Fact]
    public async Task Without_a_source_the_page_shows_what_was_placed_by_hand_with_its_installer()
    {
        await StartAsync(withSource: false);
        Publish("0.4.100", 19);
        foreach (var (name, body) in _source.Files) await File.WriteAllBytesAsync(Path.Combine(Feed, name), body);
        using var b = await SignedInAsync("admin", "motdepasse1");

        string html = await b.PageAsync("/admin/postes");

        html.Should().Contain("0.4.100");
        html.Should().Contain("/updates/RadioPlayoutPoste-win-Setup.exe");
        html.Should().Contain("Aucune source réglée");
        html.Should().NotContain("Vérifier maintenant");
        (await b.PageAsync("/admin/mon-compte")).Should().Contain("/admin/postes", "entrée de menu");
    }

    [Fact]
    public async Task With_a_source_the_page_says_what_waits_for_a_newer_server_and_the_button_takes_the_version()
    {
        await StartAsync(withSource: true);
        Publish("0.4.100", 19);
        await _mirror!.RunOnceAsync();
        using var b = await SignedInAsync("admin", "motdepasse1");
        string upToDate = await b.PageAsync("/admin/postes");
        upToDate.Should().Contain("0.4.100").And.Contain("À JOUR").And.Contain("reprises automatiquement").And.NotContain("source.exemple", "l'adresse de la source ne s'affiche pas");
        upToDate.Should().NotContain("macOS", "seul ce canal est suivi ici");

        Publish("0.4.101", 20);
        await _mirror.RunOnceAsync();
        string waiting = await b.PageAsync("/admin/postes");
        waiting.Should().Contain("0.4.101 EN ATTENTE").And.Contain("déployer");

        Publish("0.4.102", 19);
        var r = await b.PostAsync("/admin/postes", "/admin/postes?handler=Check");
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        for (int i = 0; i < 100 && !(_mirror.Status().Single().ServedVersion == "0.4.102"); i++) await Task.Delay(50);
        _mirror.Status().Single().ServedVersion.Should().Be("0.4.102");
        using var db = Db();
        (await db.Audit.CountAsync(a => a.Action == "poste.updates.check")).Should().Be(1);
    }

    [Fact]
    public async Task Only_an_administrator_of_the_whole_server_gets_in()
    {
        await StartAsync(withSource: false);
        using (var anonymous = new AdminBrowser(_api!.BaseAddress))
        {
            var r = await anonymous.GetAsync("/admin/postes");
            r.StatusCode.Should().Be(HttpStatusCode.Redirect);
            r.Headers.Location!.ToString().Should().StartWith("/admin/login");
        }
        using var prog = await SignedInAsync("prog", "motdepasse3");
        var refused = await prog.GetAsync("/admin/postes");
        refused.StatusCode.Should().Be(HttpStatusCode.Redirect);
        refused.Headers.Location!.ToString().Should().StartWith("/admin/refus");
    }

    [Theory]
    [InlineData("julie", "motdepasse4")]
    [InlineData("visiteur", "motdepasse5")]
    [InlineData("admin", "motdepasse1")]
    public async Task Any_signed_in_account_can_download_the_poste_with_the_steps_and_the_server_address(string user, string password)
    {
        await StartAsync(withSource: true);
        Publish("0.4.100", 19);
        await _mirror!.RunOnceAsync();
        using var b = await SignedInAsync(user, password);

        (await b.PageAsync("/admin/mon-compte")).Should().Contain("/admin/telecharger", "entrée de menu pour tout le monde");
        string html = await b.PageAsync("/admin/telecharger");

        html.Should().Contain("/updates/RadioPlayoutPoste-win-Setup.exe").And.Contain("0.4.100");
        html.Should().Contain("Informations complémentaires", "ce que Windows va demander, et quoi répondre");
        html.Should().Contain(_api!.BaseAddress.Authority, "l'adresse à saisir dans le poste");
        html.Should().NotContain("source.exemple", "l'état de la source reste réservé à l'administrateur");
        html.Should().NotContain("handler=Check", "rien à faire ici que télécharger");
        using var noSession = new HttpClient { BaseAddress = _api.BaseAddress };
        (await noSession.GetAsync("/updates/RadioPlayoutPoste-win-Setup.exe")).StatusCode.Should().Be(HttpStatusCode.OK, "le fichier lui-même reste public : le programme de mise à jour n'a pas de session");
    }

    [Fact]
    public async Task Download_page_needs_a_session_and_says_so_when_the_server_has_nothing_yet()
    {
        await StartAsync(withSource: false);
        using (var anonymous = new AdminBrowser(_api!.BaseAddress))
        {
            var r = await anonymous.GetAsync("/admin/telecharger");
            r.StatusCode.Should().Be(HttpStatusCode.Redirect);
            r.Headers.Location!.ToString().Should().StartWith("/admin/login");
        }
        using var b = await SignedInAsync("julie", "motdepasse4");
        (await b.PageAsync("/admin/telecharger")).Should().Contain("Demandez à la personne qui gère ce serveur").And.NotContain("Setup.exe");
    }

    [Fact]
    public async Task The_feed_serves_the_manifest_without_cache_and_never_a_download_in_progress()
    {
        await StartAsync(withSource: true);
        Publish("0.4.100", 19);
        await _mirror!.RunOnceAsync();
        string incoming = Path.Combine(Feed, ".incoming", "win");
        Directory.CreateDirectory(incoming);
        await File.WriteAllTextAsync(Path.Combine(incoming, "en-cours.nupkg"), "pas fini");
        using var http = new HttpClient { BaseAddress = _api!.BaseAddress };

        var manifest = await http.GetAsync("/updates/poste.win.json");
        manifest.StatusCode.Should().Be(HttpStatusCode.OK);
        manifest.Headers.CacheControl!.NoCache.Should().BeTrue();
        (await http.GetAsync("/updates/RadioPlayoutPoste-win-Setup.exe")).StatusCode.Should().Be(HttpStatusCode.OK, "premiere installation, sans jeton");
        (await http.GetAsync("/updates/.incoming/win/en-cours.nupkg")).StatusCode.Should().Be(HttpStatusCode.NotFound);
    }
}
