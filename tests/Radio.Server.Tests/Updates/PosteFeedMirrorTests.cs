using System.Net;
using System.Security.Cryptography;
using System.Text;
using FluentAssertions;
using Radio.Server.Core.Updates;
using Xunit;

namespace Radio.Server.Tests.Updates;

/// <summary>
/// Reprise des versions du poste (ADR-0055), sur une source en memoire et un vrai dossier : la version compatible arrive, celle qui attend un serveur plus recent reste de cote jusqu'a ce
/// qu'il soit la, jamais de retour en arriere, rien n'est mis en place tant que tout n'est pas verifie, la version d'avant reste servie jusqu'a la suivante, et un manifeste malveillant ne sort pas du dossier.
/// </summary>
public sealed class PosteFeedMirrorTests : IAsyncLifetime
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-poste-feed-" + Guid.NewGuid().ToString("N"));
    private readonly FakeSource _source = new();
    private readonly List<PosteFeedMirror> _mirrors = new();

    public Task InitializeAsync() => Task.CompletedTask;

    public async Task DisposeAsync()
    {
        foreach (var m in _mirrors) await m.DisposeAsync();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private sealed class FakeSource : HttpMessageHandler
    {
        public readonly Dictionary<string, byte[]> Files = new(StringComparer.Ordinal);
        public readonly List<string> Requests = new();
        public AuthenticationSeen? Auth;
        public Exception? Failure;
        public sealed record AuthenticationSeen(string? Scheme, string? Parameter);

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            if (Failure is not null) throw Failure;
            string name = Path.GetFileName(request.RequestUri!.AbsolutePath);
            Requests.Add(name);
            Auth = new AuthenticationSeen(request.Headers.Authorization?.Scheme, request.Headers.Authorization?.Parameter);
            return Task.FromResult(Files.TryGetValue(name, out var body)
                ? new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(body) }
                : new HttpResponseMessage(HttpStatusCode.NotFound));
        }
    }

    private static string Sha(byte[] bytes) => Convert.ToHexString(SHA256.HashData(bytes));

    /// <summary>Publie une version sur la source, comme la CI : paquet, installateur a nom fixe, manifeste de Velopack, poste.&lt;canal&gt;.json.</summary>
    private void Publish(string version, int minor = 19, int major = 1, string channel = "win")
    {
        var files = new (string Name, byte[] Body)[]
        {
            ($"RadioPlayoutPoste-{version}-full.nupkg", Encoding.UTF8.GetBytes("paquet " + version)),
            ($"RadioPlayoutPoste-{channel}-Setup.exe", Encoding.UTF8.GetBytes("installateur " + version)),
            ($"releases.{channel}.json", Encoding.UTF8.GetBytes("{\"Assets\":[\"" + version + "\"]}")),
        };
        foreach (var (name, body) in files) _source.Files[name] = body;
        string list = string.Join(",", files.Select(f => $"{{\"name\":\"{f.Name}\",\"size\":{f.Body.Length},\"sha256\":\"{Sha(f.Body)}\"}}"));
        _source.Files[$"poste.{channel}.json"] = Encoding.UTF8.GetBytes(
            $"{{\"channel\":\"{channel}\",\"version\":\"{version}\",\"commit\":\"abc1234\",\"builtUtc\":\"2026-11-06T16:00:00Z\",\"contractMajor\":{major},\"contractMinor\":{minor},\"files\":[{list}]}}");
    }

    private PosteFeedMirror Mirror((int, int)? contract = null, string? user = null)
    {
        var m = new PosteFeedMirror(new PosteFeedMirrorOptions(new Uri("https://source.exemple/feed"), _root, user, user is null ? null : "secret", Channels: new[] { "win" }, Contract: contract ?? (1, 19), Handler: _source));
        _mirrors.Add(m);
        return m;
    }

    private string Served(string name) => File.ReadAllText(Path.Combine(_root, name));
    private bool Exists(string name) => File.Exists(Path.Combine(_root, name));

    [Fact]
    public async Task Compatible_version_is_taken_with_all_its_files_and_the_read_account()
    {
        Publish("0.4.100");
        var mirror = Mirror(user: "lecture");

        await mirror.RunOnceAsync();

        Served("RadioPlayoutPoste-0.4.100-full.nupkg").Should().Be("paquet 0.4.100");
        Served("RadioPlayoutPoste-win-Setup.exe").Should().Be("installateur 0.4.100");
        Served("releases.win.json").Should().Contain("0.4.100");
        Exists("poste.win.json").Should().BeTrue();
        Directory.Exists(Path.Combine(_root, ".incoming", "win")).Should().BeFalse("le dossier de travail ne reste pas");
        _source.Auth!.Scheme.Should().Be("Basic");
        var status = mirror.Status().Single();
        status.ServedVersion.Should().Be("0.4.100");
        status.SetupFile.Should().Be("RadioPlayoutPoste-win-Setup.exe");
        status.HeldBecause.Should().BeNull();
        status.LastError.Should().BeNull();
    }

    [Fact]
    public async Task Nothing_is_downloaded_again_while_the_version_stays_the_same()
    {
        Publish("0.4.100");
        var mirror = Mirror();
        await mirror.RunOnceAsync();
        _source.Requests.Clear();

        await mirror.RunOnceAsync();

        _source.Requests.Should().Equal("poste.win.json");
    }

    [Fact]
    public async Task Version_built_for_a_newer_server_waits_until_that_server_is_deployed()
    {
        Publish("0.4.100");
        await Mirror().RunOnceAsync();

        Publish("0.4.101", minor: 20);
        var old = Mirror();
        await old.RunOnceAsync();

        Served("releases.win.json").Should().Contain("0.4.100", "le poste n'arrive jamais avant son serveur");
        Exists("RadioPlayoutPoste-0.4.101-full.nupkg").Should().BeFalse();
        var status = old.Status().Single();
        status.ServedVersion.Should().Be("0.4.100");
        status.AvailableVersion.Should().Be("0.4.101");
        status.HeldBecause.Should().Contain("1.20").And.Contain("1.19");

        // Le serveur deploye a ce contrat reprend la version qui l'attendait.
        await Mirror(contract: (1, 20)).RunOnceAsync();
        Served("releases.win.json").Should().Contain("0.4.101");
    }

    [Fact]
    public async Task Other_major_contract_is_never_taken_and_an_older_minor_is()
    {
        Publish("0.4.100", major: 2, minor: 0);
        var mirror = Mirror();
        await mirror.RunOnceAsync();
        Exists("poste.win.json").Should().BeFalse("ce serveur refuserait ce poste");
        mirror.Status().Single().HeldBecause.Should().Contain("2.0");

        Publish("0.4.101", minor: 18);
        await mirror.RunOnceAsync();
        Served("releases.win.json").Should().Contain("0.4.101", "un poste un peu plus ancien que le serveur reste compatible");
    }

    [Fact]
    public async Task Never_goes_back_to_an_older_version()
    {
        Publish("0.4.120");
        var mirror = Mirror();
        await mirror.RunOnceAsync();

        Publish("0.4.99");
        await mirror.RunOnceAsync();

        Served("releases.win.json").Should().Contain("0.4.120", "120 est plus recent que 99, numeriquement");
    }

    [Fact]
    public async Task Bad_checksum_leaves_the_served_version_untouched_and_the_next_good_publication_recovers()
    {
        Publish("0.4.100");
        var mirror = Mirror();
        await mirror.RunOnceAsync();

        // Le dernier fichier de la liste a une mauvaise empreinte : les deux premiers ont deja ete telecharges.
        Publish("0.4.101");
        string manifest = Encoding.UTF8.GetString(_source.Files["poste.win.json"]);
        _source.Files["poste.win.json"] = Encoding.UTF8.GetBytes(manifest.Replace(Sha(_source.Files["releases.win.json"]), new string('0', 64)));

        await mirror.RunOnceAsync();

        Served("releases.win.json").Should().Contain("0.4.100");
        Served("RadioPlayoutPoste-win-Setup.exe").Should().Be("installateur 0.4.100", "rien n'est mis en place tant que tout n'est pas verifie");
        Exists("RadioPlayoutPoste-0.4.101-full.nupkg").Should().BeFalse();
        mirror.Status().Single().LastError.Should().Contain("SHA-256");

        Publish("0.4.102");
        await mirror.RunOnceAsync();
        Served("releases.win.json").Should().Contain("0.4.102");
        mirror.Status().Single().LastError.Should().BeNull();
    }

    [Fact]
    public async Task Previous_version_stays_served_until_the_next_one_and_the_fixed_setup_name_survives()
    {
        var mirror = Mirror();
        Publish("0.4.100");
        await mirror.RunOnceAsync();
        Publish("0.4.101");
        await mirror.RunOnceAsync();
        Exists("RadioPlayoutPoste-0.4.100-full.nupkg").Should().BeTrue("un poste venait peut-etre de lire l'ancien manifeste");

        Publish("0.4.102");
        await mirror.RunOnceAsync();

        Exists("RadioPlayoutPoste-0.4.100-full.nupkg").Should().BeFalse();
        Exists("RadioPlayoutPoste-0.4.101-full.nupkg").Should().BeTrue();
        Exists("RadioPlayoutPoste-0.4.102-full.nupkg").Should().BeTrue();
        Served("RadioPlayoutPoste-win-Setup.exe").Should().Be("installateur 0.4.102");
    }

    [Fact]
    public async Task Source_down_or_channel_not_published_changes_nothing_and_throws_nothing()
    {
        var mirror = Mirror();
        await mirror.RunOnceAsync();
        mirror.Status().Single().LastError.Should().BeNull("rien de publie pour ce systeme n'est pas une panne");

        Publish("0.4.100");
        await mirror.RunOnceAsync();
        _source.Failure = new HttpRequestException("source injoignable");
        await mirror.RunOnceAsync();

        Served("releases.win.json").Should().Contain("0.4.100");
        mirror.Status().Single().LastError.Should().Contain("source injoignable");

        // Le message d'une panne de reseau nomme l'hote : il ne sort pas de cette facon dans l'administration.
        _source.Failure = new HttpRequestException("Name or service not known (source.exemple:443)");
        await mirror.RunOnceAsync();
        mirror.Status().Single().LastError.Should().Contain("Name or service not known").And.NotContain("source.exemple");
    }

    [Theory]
    [InlineData("../evil.exe")]
    [InlineData("..\\\\evil.exe")]
    [InlineData("a/b.exe")]
    [InlineData(".cache")]
    [InlineData("poste.win.json")]
    public void Unsafe_file_names_are_refused(string name)
    {
        string raw = $"{{\"channel\":\"win\",\"version\":\"0.4.1\",\"contractMajor\":1,\"contractMinor\":19,\"files\":[{{\"name\":\"{name}\",\"size\":1,\"sha256\":\"{new string('0', 64)}\"}},{{\"name\":\"releases.win.json\",\"size\":1,\"sha256\":\"{new string('0', 64)}\"}}]}}";
        var act = () => PosteFeedMirror.Parse(raw, "win");
        act.Should().Throw<InvalidDataException>().WithMessage("*refusé*");
    }

    [Fact]
    public void Manifest_of_another_channel_or_without_its_release_list_is_refused()
    {
        string file = $"{{\"name\":\"a.nupkg\",\"size\":1,\"sha256\":\"{new string('0', 64)}\"}}";
        var wrong = () => PosteFeedMirror.Parse($"{{\"channel\":\"osx\",\"version\":\"0.4.1\",\"contractMajor\":1,\"contractMinor\":19,\"files\":[{file}]}}", "win");
        wrong.Should().Throw<InvalidDataException>().WithMessage("*canal*");
        var noRelease = () => PosteFeedMirror.Parse($"{{\"channel\":\"win\",\"version\":\"0.4.1\",\"contractMajor\":1,\"contractMinor\":19,\"files\":[{file}]}}", "win");
        noRelease.Should().Throw<InvalidDataException>().WithMessage("*releases.win.json*");
    }

    [Fact]
    public void Credentials_in_the_source_address_are_refused_so_they_never_reach_the_log()
    {
        var act = () => new PosteFeedMirror(new PosteFeedMirrorOptions(new Uri("https://lecture:secret@source.exemple/feed"), _root));
        act.Should().Throw<ArgumentException>().WithMessage("*identifiants*");
    }

    [Theory]
    [InlineData("0.4.120", "0.4.99", 1)]
    [InlineData("0.4.99", "0.4.120", -1)]
    [InlineData("0.4.1", "0.4.1", 0)]
    [InlineData("1.0.0", "0.9.999", 1)]
    public void Versions_compare_number_by_number(string a, string b, int sign) => Math.Sign(PosteFeedMirror.Compare(a, b)).Should().Be(sign);
}
