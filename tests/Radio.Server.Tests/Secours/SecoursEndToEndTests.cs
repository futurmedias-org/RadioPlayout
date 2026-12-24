using System.Collections.Concurrent;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Text;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Diagnostics;
using Xunit;
using static Radio.Server.Tests.Secours.SecoursTestData;

namespace Radio.Server.Tests.Secours;

/// <summary>
/// Le secours au complet, vrai ffmpeg : encodeur permanent, moteur, relais, sondes. Sans Icecast : <see cref="MiniIcecastServer"/> recoit la source de secours, le statut est faux.
/// Avec un vrai Icecast (RADIO_TEST_ICECAST=hote:port, mot de passe RADIO_TEST_ICECAST_PASSWORD, xml avec le repli de /radio) : le meme cycle, avec le vrai repli, un auditeur et une
/// fausse source principale. Le passage de vrais auditeurs par un vrai serveur a ete joue a la main (ADR-0051, « Verifications »).
/// </summary>
public sealed class SecoursEndToEndTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly int _stationId;
    private static readonly string? Ffmpeg = FfmpegDecoderFactory.Locate();

    public SecoursEndToEndTests()
    {
        using var db = _database.Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "UTC" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    public void Dispose() => _database.Dispose();

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    private DateTime _anchorUtc;

    private async Task SeedLinesAsync(string title = "Titre à l'antenne")
    {
        await using var writer = new Radio.Server.Core.DurableWriter(_database.Db);
        var pl = await new Radio.Server.Core.PlaylistStore(_stationId, _database.Db, writer).LoadAsync();
        var a = Next(title, 0);
        a.Status = EntryStatus.Playing;
        _anchorUtc = DateTime.UtcNow.AddSeconds(-15);
        a.StartedAtUtc = _anchorUtc;
        a.AirAnchorUtc = _anchorUtc;
        pl.Append(a);
        pl.Append(Next("Suivant", 0));
        (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
    }

    [SkippableFact]
    public async Task The_real_encoder_stays_connected_in_silence_then_plays_with_the_title_and_goes_back_to_silence()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable (RADIO_FFMPEG)");
        using var icecast = new MiniIcecastServer { RefuseBusyMount = true };
        icecast.Start();
        var service = new EncoderProfileService(_database.Db);
        await service.SaveAsync(Local() with { Id = 0, StationId = _stationId, Host = "127.0.0.1", Port = icecast.Port, User = "source", Password = "hackme" });
        await SeedLinesAsync();

        var options = new SecoursOptions
        {
            FfmpegPath = Ffmpeg!,
            CheckFilesExist = false,
            Icecast = new HouseIcecastOptions("127.0.0.1", icecast.Port),
            Decoders = new ConstDecoderFactory(),
            Engine = new AudioEngineOptions(PlayerRingSeconds: 2),
            PollInterval = TimeSpan.FromMilliseconds(50),
            SnapshotInterval = TimeSpan.FromMilliseconds(100),
            StationsInterval = TimeSpan.FromMilliseconds(200),
            ReturnDelay = TimeSpan.FromMilliseconds(200),
            ReturnFade = TimeSpan.FromMilliseconds(200),
            GainDb = -3,
        };
        var monitor = new FakeMonitor();
        monitor.SourceOn("/radio");
        var readOnly = RadioDbReadOnly.Guarded(_database.Options);
        await using var secours = new SecoursService(() => new RadioDbContext(readOnly), options, monitor: monitor);
        secours.Start();

        await WaitUntil(() => icecast.LiveMounts.Contains("/radio-secours"), 10, "encodeur connecte au montage de secours");
        icecast.LastContentType.Should().Be("audio/mpeg");
        await WaitUntil(() => icecast.BytesReceived > 8000, 10, "du silence encode part en continu");
        await WaitUntil(() => icecast.Metadata.Contains("Artiste - Titre à l'antenne"), 10, "le titre est deja en place sur le montage de secours");
        secours.Stations[0].State.Should().Be(SecoursState.Standby);

        monitor.SourceOn();
        await WaitUntil(() => secours.Stations[0].Current?.Title == "Titre à l'antenne", 10, "le titre reprend");
        secours.Stations[0].Position.TotalSeconds.Should().BeApproximately((DateTime.UtcNow - _anchorUtc).TotalSeconds, 1.5, "a sa position d'horloge");
        long during = icecast.BytesReceived;
        await WaitUntil(() => icecast.BytesReceived > during + 8000, 5, "le flux continue");
        icecast.SourceConnections.Should().Be(1, "meme connexion du silence a la musique");

        monitor.SourceOn("/radio");
        await WaitUntil(() => secours.Stations[0].State == SecoursState.Standby, 10, "retour au silence");
        long after = icecast.BytesReceived;
        await WaitUntil(() => icecast.BytesReceived > after + 4000, 5, "le silence continue");
        icecast.SourceConnections.Should().Be(1);
    }

    // ------------------------------------------------------------------ vrai Icecast (facultatif)

    private static (string Host, int Port)? RealIcecast()
    {
        var spec = Environment.GetEnvironmentVariable("RADIO_TEST_ICECAST");
        if (string.IsNullOrWhiteSpace(spec)) return null;
        var parts = spec.Split(':');
        return (parts[0], int.Parse(parts[1], System.Globalization.CultureInfo.InvariantCulture));
    }

    /// <summary>Un auditeur brut : compte les octets et garde le temps de la derniere arrivee.</summary>
    private sealed class Listener : IDisposable
    {
        private readonly TcpClient _client = new();
        private readonly CancellationTokenSource _cts = new();
        public long Bytes;
        public bool Closed;
        public Listener(string host, int port, string mount)
        {
            _client.Connect(host, port);
            var s = _client.GetStream();
            s.Write(Encoding.ASCII.GetBytes($"GET {mount} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: test\r\n\r\n"));
            _ = Task.Run(async () =>
            {
                var buf = new byte[8192];
                try
                {
                    while (true)
                    {
                        int n = await s.ReadAsync(buf, _cts.Token);
                        if (n <= 0) break;
                        Interlocked.Add(ref Bytes, n);
                    }
                }
                catch (Exception) { }
                Closed = true;
            });
        }
        public void Dispose() { _cts.Cancel(); _client.Dispose(); }
    }

    [SkippableFact]
    public async Task With_a_real_icecast_the_listener_survives_the_loss_of_the_source()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable (RADIO_FFMPEG)");
        Skip.If(RealIcecast() is null, "RADIO_TEST_ICECAST absent");
        var (host, port) = RealIcecast()!.Value;
        string password = Environment.GetEnvironmentVariable("RADIO_TEST_ICECAST_PASSWORD") ?? "hackme";
        var service = new EncoderProfileService(_database.Db);
        var local = await service.SaveAsync(Local() with { Id = 0, StationId = _stationId, Host = host, Port = port, User = "source", Password = password });
        await SeedLinesAsync();

        // Fausse source principale : un sinus par un vrai encodeur, comme le ferait le serveur.
        var main = new StreamEncoder(local, Ffmpeg!, new TonePcmSource(new AudioFormat(48000, 2)));
        main.Start();
        await WaitUntil(() => main.Status.State == EncoderState.Streaming, 10, "source principale connectee");

        var options = new SecoursOptions
        {
            FfmpegPath = Ffmpeg!,
            CheckFilesExist = false,
            Icecast = new HouseIcecastOptions(host, port),
            Decoders = new ConstDecoderFactory(),
            Engine = new AudioEngineOptions(PlayerRingSeconds: 2),
            ReturnDelay = TimeSpan.FromMilliseconds(500),
        };
        var readOnly = RadioDbReadOnly.Guarded(_database.Options);
        await using var secours = new SecoursService(() => new RadioDbContext(readOnly), options);
        secours.Start();
        await WaitUntil(() => secours.Stations.Count == 1 && secours.Stations[0].State == SecoursState.Standby, 15, "en veille");
        secours.Stations[0].OutputStatus!.Target.Should().EndWith("/radio-secours");

        using var listener = new Listener(host, port, "/radio");
        await WaitUntil(() => Interlocked.Read(ref listener.Bytes) > 20_000, 10, "l'auditeur recoit");

        await main.DisposeAsync(); // la source tombe
        await WaitUntil(() => secours.Stations[0].State == SecoursState.OnAir, 5, "le secours prend le relais");
        await WaitUntil(() => secours.Stations[0].Current?.Title == "Titre à l'antenne", 5, "le titre reprend");
        long mid = Interlocked.Read(ref listener.Bytes);
        // Icecast publie le montage sans source (fallback en route) une seconde plus tard : le secours ne doit pas s'y tromper.
        await Task.Delay(3000);
        listener.Closed.Should().BeFalse("Icecast a passe l'auditeur au montage de secours");
        Interlocked.Read(ref listener.Bytes).Should().BeGreaterThan(mid + 20_000);
        secours.Stations[0].State.Should().Be(SecoursState.OnAir, "le montage republie sans source n'est pas un retour");

        await using var back = new StreamEncoder(local, Ffmpeg!, new TonePcmSource(new AudioFormat(48000, 2)));
        back.Start();
        await WaitUntil(() => secours.Stations[0].State == SecoursState.Standby, 15, "retour au silence");
        listener.Closed.Should().BeFalse("fallback-override ramene l'auditeur sur la source");
    }
}
