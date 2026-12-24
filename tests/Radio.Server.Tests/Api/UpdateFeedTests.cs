using System.Net;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Api;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Flux de mise a jour du client Windows (ADR-0037) : /updates/ sert le dossier RADIO_UPDATES_ROOT tel quel, sans jeton ni en-tete de
/// contrat, manifestes jamais mis en cache, paquets en octets bruts, pas de listage de dossier. API reelle (Kestrel sur un port libre)
/// en mode « donnees seules » (aucune station tenue), base SQLite de test (TestDatabase).
/// </summary>
public sealed class UpdateFeedTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-updates-" + Guid.NewGuid().ToString("N"));
    private ApiServer? _api;

    public async Task InitializeAsync()
    {
        RadioDbContext Db() => _database.Db();
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        // Le dossier n'existe pas encore : l'API le cree (premier demarrage d'un serveur frais).
        string feed = Path.Combine(_root, "updates");
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", UpdatesRoot = feed });
        Directory.Exists(feed).Should().BeTrue("le dossier du flux est cree au demarrage");
        await File.WriteAllTextAsync(Path.Combine(feed, "releases.win.json"), """{"Assets":[{"PackageId":"RadioPlayoutClient","Version":"0.2.0","Type":"Full","FileName":"RadioPlayoutClient-0.2.0-full.nupkg"}]}""");
        await File.WriteAllTextAsync(Path.Combine(feed, "assets.win.json"), """{"Assets":[]}""");
        await File.WriteAllTextAsync(Path.Combine(feed, "RELEASES"), "0123456789ABCDEF RadioPlayoutClient-0.2.0-full.nupkg 4");
        await File.WriteAllBytesAsync(Path.Combine(feed, "RadioPlayoutClient-0.2.0-full.nupkg"), new byte[] { 0x50, 0x4B, 0x03, 0x04 });
        await File.WriteAllBytesAsync(Path.Combine(feed, "RadioPlayoutClient-win-Setup.exe"), new byte[] { 0x4D, 0x5A, 0x90, 0x00 });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    [Fact]
    public async Task Manifest_packages_and_setup_are_served_without_token_or_contract()
    {
        using var http = new HttpClient { BaseAddress = _api!.BaseAddress };

        var manifest = await http.GetAsync("/updates/releases.win.json");
        manifest.StatusCode.Should().Be(HttpStatusCode.OK);
        manifest.Content.Headers.ContentType!.MediaType.Should().Be("application/json");
        manifest.Headers.CacheControl!.NoCache.Should().BeTrue("le poste doit voir une version des qu'elle est deposee");
        (await manifest.Content.ReadAsStringAsync()).Should().Contain("RadioPlayoutClient-0.2.0-full.nupkg");

        var assets = await http.GetAsync("/updates/assets.win.json");
        assets.StatusCode.Should().Be(HttpStatusCode.OK);
        assets.Headers.CacheControl!.NoCache.Should().BeTrue("tout manifeste JSON est revalide");

        var releases = await http.GetAsync("/updates/RELEASES");
        releases.StatusCode.Should().Be(HttpStatusCode.OK, "fichier sans extension servi quand meme");
        releases.Content.Headers.ContentType!.MediaType.Should().Be("application/octet-stream");
        releases.Headers.CacheControl!.NoCache.Should().BeTrue();

        var package = await http.GetAsync("/updates/RadioPlayoutClient-0.2.0-full.nupkg");
        package.StatusCode.Should().Be(HttpStatusCode.OK);
        package.Content.Headers.ContentType!.MediaType.Should().Be("application/octet-stream");
        package.Headers.CacheControl!.MaxAge.Should().Be(TimeSpan.FromHours(1), "un paquet ne change jamais sous le meme nom");
        (await package.Content.ReadAsByteArrayAsync()).Should().Equal(0x50, 0x4B, 0x03, 0x04);

        var setup = await http.GetAsync("/updates/RadioPlayoutClient-win-Setup.exe");
        setup.StatusCode.Should().Be(HttpStatusCode.OK);
        setup.Content.Headers.ContentType!.MediaType.Should().Be("application/octet-stream");

        var head = await http.SendAsync(new HttpRequestMessage(HttpMethod.Head, "/updates/RadioPlayoutClient-0.2.0-full.nupkg"));
        head.StatusCode.Should().Be(HttpStatusCode.OK, "Velopack sonde la taille avant de telecharger");
        head.Content.Headers.ContentLength.Should().Be(4);
    }

    [Fact]
    public async Task Directory_listing_is_off_and_the_api_stays_guarded()
    {
        using var http = new HttpClient { BaseAddress = _api!.BaseAddress };
        (await http.GetAsync("/updates/")).StatusCode.Should().Be(HttpStatusCode.NotFound, "pas de listage");
        (await http.GetAsync("/updates")).StatusCode.Should().Be(HttpStatusCode.NotFound);
        (await http.GetAsync("/updates/absent.nupkg")).StatusCode.Should().Be(HttpStatusCode.NotFound);
        (await http.GetAsync("/updates/../radio.db")).StatusCode.Should().Be(HttpStatusCode.NotFound, "pas de sortie du dossier");
        (await http.GetAsync("/api/version")).StatusCode.Should().Be(HttpStatusCode.OK, "l'API publique reste la");
        (await http.GetAsync("/api/stations")).StatusCode.Should().Be(HttpStatusCode.BadRequest, "les routes API exigent toujours le contrat");
    }
}
