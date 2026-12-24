using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Xunit;
using static Radio.Server.Tests.Secours.SecoursTestData;

namespace Radio.Server.Tests.Secours;

/// <summary>Ce que le serveur sait du secours sans lui parler (image a part, peut-etre plus ancienne) : la liste du chart, et les sorties en base.</summary>
public sealed class SecoursCoverageTests
{
    private static readonly HouseIcecastOptions House = new("icecast-local");
    private static readonly IReadOnlyDictionary<long, string> NoRelay = new Dictionary<long, string>();

    private static SecoursReadiness Evaluate(params EncoderProfileDto[] profiles) => SecoursReadiness.Evaluate("RADIO", profiles, NoRelay, House);

    [Fact]
    public void The_list_of_the_chart_says_which_stations_are_covered()
    {
        SecoursCoverage.Parse(null).IsEmpty.Should().BeTrue("sans variable : ni avertissement, ni alerte, ni metrique");
        SecoursCoverage.Parse("  ").IsEmpty.Should().BeTrue();
        var two = SecoursCoverage.Parse("RADIO, autre");
        two.IsEmpty.Should().BeFalse();
        two.Covers("radio").Should().BeTrue();
        two.Covers("AUTRE").Should().BeTrue();
        two.Covers("TROISIEME").Should().BeFalse();
        SecoursCoverage.Parse("*").Covers("NIMPORTE").Should().BeTrue();
    }

    [Fact]
    public void An_active_local_output_on_the_station_mount_feeds_the_secours()
    {
        var r = Evaluate(Local(id: 3), External());
        r.CanTakeOver.Should().BeTrue();
        r.Problem.Should().BeNull();
        r.FeedId.Should().Be(3);
        r.FeedName.Should().Be("web");
        r.Mount.Should().Be("/radio");
        r.Feeds(3).Should().BeTrue();
        r.Feeds(2).Should().BeFalse("une sortie externe n'alimente pas le repli");
    }

    [Fact]
    public void A_disabled_output_is_named_with_the_consequence()
    {
        var r = Evaluate(Local(enabled: false));
        r.CanTakeOver.Should().BeFalse();
        r.FeedId.Should().Be(1, "la sortie a reactiver");
        r.Feeds(1).Should().BeFalse("desactivee, elle n'alimente plus rien");
        r.Problem.Should().Contain("« web »").And.Contain("/radio").And.Contain("désactivée").And.Contain("flux de secours");
    }

    [Fact]
    public void Without_any_output_the_problem_says_so()
    {
        var r = Evaluate();
        r.CanTakeOver.Should().BeFalse();
        r.FeedId.Should().BeNull();
        r.Problem.Should().Contain("Aucune sortie vers /radio");
    }

    [Fact]
    public void Only_the_station_mount_on_the_local_icecast_counts()
    {
        Evaluate(Local(mount: "/autre")).CanTakeOver.Should().BeFalse("le chart ne donne un repli qu'a /<code>");
        Evaluate(Local(host: "flux.example.org")).CanTakeOver.Should().BeFalse("pas sur l'Icecast local");
        Evaluate(Local(mount: "/RADIO")).CanTakeOver.Should().BeTrue("casse ignoree, comme le choix du processus de secours");
        SecoursReadiness.Evaluate("RADIO", new[] { Local(host: "flux.example.org") }, NoRelay, null).CanTakeOver.Should().BeTrue("Icecast local inconnu de ce serveur : le montage seul decide");
    }

    [Fact]
    public void A_relayed_output_or_an_unsupported_format_does_not_feed_it()
    {
        SecoursReadiness.Evaluate("RADIO", new[] { Local(id: 4) }, new Dictionary<long, string> { [4] = "/source" }, House).CanTakeOver.Should().BeFalse();
        var flac = Evaluate(Local(codec: StreamCodec.Flac));
        flac.CanTakeOver.Should().BeFalse();
        flac.Problem.Should().Contain("FLAC").And.Contain("MP3 et AAC");
        Evaluate(Local(codec: StreamCodec.Aac)).CanTakeOver.Should().BeTrue();
    }

    /// <summary>
    /// Faux Icecast local : repond 200 (une source tient le montage) pour les montages donnes, 404 sinon ; <paramref name="silent"/> : accepte et ne repond jamais.
    /// Le secours tient en permanence /&lt;code&gt;-secours (encodeur de silence) : c'est ce que le serveur regarde au demarrage.
    /// </summary>
    private sealed class FakeIcecast : IDisposable
    {
        private readonly System.Net.Sockets.TcpListener _listener = new(System.Net.IPAddress.Loopback, 0);
        private readonly CancellationTokenSource _cts = new();
        public FakeIcecast(bool silent, params string[] mounts)
        {
            _listener.Start();
            Port = ((System.Net.IPEndPoint)_listener.LocalEndpoint).Port;
            _ = Task.Run(async () =>
            {
                while (!_cts.IsCancellationRequested)
                {
                    System.Net.Sockets.TcpClient client;
                    try { client = await _listener.AcceptTcpClientAsync(_cts.Token); } catch { return; }
                    _ = Task.Run(async () =>
                    {
                        using (client)
                        {
                            var stream = client.GetStream();
                            var buffer = new byte[2048];
                            int n = await stream.ReadAsync(buffer);
                            lock (Requests) Requests.Add(System.Text.Encoding.ASCII.GetString(buffer, 0, n).Split("\r\n")[0]);
                            if (silent) { try { await Task.Delay(Timeout.Infinite, _cts.Token); } catch { } return; }
                            string path = System.Text.Encoding.ASCII.GetString(buffer, 0, n).Split(' ')[1];
                            string answer = mounts.Contains(path)
                                ? "HTTP/1.0 200 OK\r\nContent-Type: audio/mpeg\r\nicy-name: secours\r\n\r\n"
                                : "HTTP/1.0 404 File Not Found\r\nContent-Type: text/html\r\n\r\n";
                            await stream.WriteAsync(System.Text.Encoding.ASCII.GetBytes(answer));
                            if (mounts.Contains(path)) { await stream.WriteAsync(new byte[4096]); try { await Task.Delay(2000, _cts.Token); } catch { } }
                        }
                    });
                }
            });
        }
        public int Port { get; }
        public List<string> Requests { get; } = new();
        public void Dispose() { _cts.Cancel(); _listener.Stop(); }
    }

    [Fact]
    public async Task At_startup_the_server_knows_whether_the_secours_held_the_air_during_its_stop()
    {
        // Complement du 2026-11-08 (relecture) : couverte, alimentee, et le secours tourne (sa source tient /radio-secours sur l'Icecast local).
        using var icecast = new FakeIcecast(silent: false, "/radio-secours");
        using var database = new TestDatabase();
        int id;
        using (var db = database.Db())
        {
            db.Database.EnsureCreated();
            var st = new Radio.Server.Data.Station { Code = "RADIO", Name = "Ma radio", TimeZone = "UTC" };
            db.Stations.Add(st);
            db.SaveChanges();
            id = st.Id;
            db.EncoderProfiles.Add(new Radio.Server.Data.EncoderProfileRow { StationId = id, Name = "web", ServerKind = StreamServerKind.Icecast2, Host = "127.0.0.1", Port = icecast.Port, Mount = "/radio", Codec = StreamCodec.Mp3 });
            db.SaveChanges();
        }
        var house = new HouseIcecastOptions("127.0.0.1", icecast.Port);
        Task<(bool Held, string Why)> Ask(string coverage, Func<Radio.Server.Data.RadioDbContext>? db = null)
            => new SecoursWatch(db ?? database.Db, SecoursCoverage.Parse(coverage), house).HeldTheAirAsync(id, "RADIO", TimeSpan.FromSeconds(1));

        var held = await Ask("RADIO");
        held.Held.Should().BeTrue(held.Why);
        lock (icecast.Requests) icecast.Requests.Should().ContainSingle().Which.Should().StartWith("GET /radio-secours ");
        (await Ask("*")).Held.Should().BeTrue();
        (await Ask("AUTRE", () => throw new InvalidOperationException("aucune requete attendue"))).Should().Be((false, "station hors de RADIO_SECOURS_STATIONS"));
        (await Ask("")).Held.Should().BeFalse("pas de secours");

        var unreadable = await Ask("RADIO", () => throw new InvalidOperationException("base injoignable"));
        unreadable.Held.Should().BeFalse("base illisible : regle d'avant, jamais « passé pendant l'arrêt » sur une supposition");
        unreadable.Why.Should().Contain("base injoignable");

        using (var db = database.Db())
        {
            db.EncoderProfiles.Single().IsEnabled = false;
            db.SaveChanges();
        }
        (await Ask("RADIO")).Held.Should().BeFalse("sortie locale desactivee : le secours n'avait pas de source, les auditeurs n'ont rien entendu");
    }

    [Theory]
    [InlineData("absent")]
    [InlineData("muet")]
    [InlineData("eteint")]
    public async Task A_secours_that_does_not_hold_its_mount_did_not_hold_the_air(string icecastState)
    {
        // Pod de secours arrete ou en echec, station reactivee qu'il n'a pas encore reprise : pas de source sur /radio-secours. Icecast muet ou eteint : personne n'a rien entendu.
        using var icecast = new FakeIcecast(silent: icecastState == "muet", icecastState == "absent" ? new[] { "/autre-secours" } : new[] { "/radio-secours" });
        int port = icecast.Port;
        if (icecastState == "eteint") icecast.Dispose();
        using var database = new TestDatabase();
        int id;
        using (var db = database.Db())
        {
            db.Database.EnsureCreated();
            var st = new Radio.Server.Data.Station { Code = "RADIO", Name = "Ma radio", TimeZone = "UTC" };
            db.Stations.Add(st);
            db.SaveChanges();
            id = st.Id;
            db.EncoderProfiles.Add(new Radio.Server.Data.EncoderProfileRow { StationId = id, Name = "web", ServerKind = StreamServerKind.Icecast2, Host = "127.0.0.1", Port = port, Mount = "/radio", Codec = StreamCodec.Mp3 });
            db.SaveChanges();
        }
        var sw = System.Diagnostics.Stopwatch.StartNew();
        var r = await new SecoursWatch(database.Db, SecoursCoverage.Parse("RADIO"), new HouseIcecastOptions("127.0.0.1", port)).HeldTheAirAsync(id, "RADIO", TimeSpan.FromMilliseconds(800));
        r.Held.Should().BeFalse();
        r.Why.Should().Contain("/radio-secours");
        sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(3), "le demarrage de la station n'attend jamais plus que la borne");
    }

    [Fact]
    public void No_address_nor_password_in_the_text_that_leaves_for_discord()
    {
        foreach (var r in new[] { Evaluate(Local(enabled: false)), Evaluate(), Evaluate(Local(codec: StreamCodec.Opus)) })
            r.Problem.Should().NotContain("icecast-local").And.NotContain("motdepasse");
    }
}
