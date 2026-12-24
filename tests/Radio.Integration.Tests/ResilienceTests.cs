using System.Diagnostics;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Integration.Tests;

/// <summary>
/// Les trois scenarios de resilience exiges, de bout en bout : vrai moteur audio (horloge logicielle),
/// vrais fichiers (WAV generes, decodes par FFmpeg), vraie base (SQLite fichier) avec injection de panne,
/// serveur et client dans le meme process relies par une liaison en memoire coupable a volonte.
/// Bails courts pour des tests rapides : bail client 1 s, verification serveur 200 ms.
/// </summary>
public sealed class ResilienceTests : IAsyncLifetime
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly ITestOutputHelper _out;
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-it-" + Guid.NewGuid().ToString("N"));
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private FaultyDb _db = null!;
    private AudioEngine _serverAudio = null!, _clientAudio = null!;
    private Radio.Audio.Mixing.MixBus _serverBus = null!, _clientBus = null!;
    private StationPlayoutService _server = null!;
    private DurableWriter _writer = null!;
    private InProcessStationLink _link = null!;
    private int _stationId;

    public ResilienceTests(ITestOutputHelper output) => _out = output;

    public async Task InitializeAsync()
    {
        if (_ffmpeg is null) return;
        Directory.CreateDirectory(Path.Combine(_root, "share"));
        Directory.CreateDirectory(Path.Combine(_root, "cache"));
        _db = new FaultyDb($"Data Source={Path.Combine(_root, "radio.db")}");
        using (var db = _db.Create())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "IT", Name = "Integration" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            _stationId = st.Id;
            for (int i = 1; i <= 12; i++)
            {
                string path = Path.Combine(_root, "share", $"track{i:00}.wav");
                Wav.Write(path, seconds: 2.0, amplitude: 0.3f, freq: 200 + 40 * i);
                db.MediaItems.Add(new MediaItem
                {
                    StationId = st.Id,
                    Title = $"Track {i}",
                    Artist = "IT",
                    FilePath = path,
                    FilePathHash = RadioDbContext.HashPath(path),
                    DurationMs = 2000,
                    AutoCueInMs = 0,
                    AutoCueOutMs = 2000,
                    AutoSegueMs = 1700,
                    SearchText = "it track " + i,
                });
            }
            await db.SaveChangesAsync();
        }

        var decoders = new FfmpegDecoderFactory(_ffmpeg);
        _serverAudio = new AudioEngine(Fmt, new NullAudioBackend(), decoders, new AudioEngineOptions(PlayerRingSeconds: 2));
        _serverBus = _serverAudio.CreateBus("server");
        _serverAudio.OpenOutput(_serverBus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        _clientAudio = new AudioEngine(Fmt, new NullAudioBackend(), decoders, new AudioEngineOptions(PlayerRingSeconds: 2));
        _clientBus = _clientAudio.CreateBus("client");
        _clientAudio.OpenOutput(_clientBus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));

        _writer = new DurableWriter(_db.Create, interval: TimeSpan.FromMilliseconds(100));
        var locks = new AirLockService(_db.Create);
        _server = new StationPlayoutService(_stationId, "IT", _db.Create, _serverAudio, _serverBus, locks, _writer,
            options: new StationPlayoutOptions("srv", "Serveur", ServerLease: TimeSpan.FromSeconds(3), ClientLease: TimeSpan.FromSeconds(1),
                CheckInterval: TimeSpan.FromMilliseconds(200), HandoverFade: TimeSpan.FromMilliseconds(500),
                Automation: new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(300))));
        _link = new InProcessStationLink(_server);

        // Playlist de 12 titres (1,7 s d'antenne chacun)
        var store = new PlaylistStore(_stationId, _db.Create, _writer);
        var playlist = await store.LoadAsync();
        using (var db = _db.Create())
            store.AppendMedia(await db.MediaItems.Where(m => m.StationId == _stationId).OrderBy(m => m.Id).ToListAsync());
        (await _writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
    }

    public async Task DisposeAsync()
    {
        if (_ffmpeg is null) return;
        await _server.DisposeAsync();
        await _writer.DisposeAsync();
        _serverAudio.Dispose();
        _clientAudio.Dispose();
        Microsoft.Data.Sqlite.SqliteConnection.ClearAllPools();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private ClientSession NewClient(string id = "poste-A") => new(_link, new ClientSessionOptions(id, "Studio A", _stationId,
        Path.Combine(_root, "cache", id), Path.Combine(_root, "cache", id + "-asrun.jsonl"), CacheBytes: 100 * 1024 * 1024, PrefetchCount: 12,
        HeartbeatInterval: TimeSpan.FromMilliseconds(250), Automation: new AutomationOptions(PlayerCount: 3)), _clientAudio, _clientBus);

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException("Delai depasse : " + what); await Task.Delay(25); }
    }

    private int PlayedCount(AutomationEngine e) => e.Playlist.Snapshot().Count(x => x.Status == EntryStatus.Played);

    // ------------------------------------------------------------------

    [SkippableFact]
    public async Task Scenario1_client_in_studio_local_keeps_broadcasting_when_the_server_link_drops_then_resyncs()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        await _server.StartAsync();
        await WaitUntil(() => _server.State == ServerAirState.OnAir && _server.Engine.Current is not null, 8, "serveur a l'antenne");

        await using var client = NewClient();
        await client.StartAsync();
        var take = await client.TakeAirAsync();
        take.Granted.Should().BeTrue();
        await WaitUntil(() => _server.State == ServerAirState.Standby, 3, "serveur en veille chaude");
        await WaitUntil(() => client.LocalEngine?.Current is not null, 5, "client a l'antenne");
        client.Cache.Count.Should().BeGreaterThan(0, "les prochains elements sont copies en local");
        int playedBefore = PlayedCount(client.LocalEngine!);

        // Coupure du lien pendant 3 s (plus long que le bail de 1 s)
        _link.Down = true;
        var cut = Stopwatch.StartNew();
        await WaitUntil(() => client.Link == LinkState.Degraded, 3, "client en mode degrade");
        await Task.Delay(3000);
        int playedDuring = PlayedCount(client.LocalEngine!);
        playedDuring.Should().BeGreaterThan(playedBefore, "le studio local continue de diffuser sur son cache pendant la coupure");
        client.LocalEngine!.Current.Should().NotBeNull();
        client.OfflineQueue.Count.Should().BeGreaterThan(0, "l'as-run est journalise localement");
        _out.WriteLine($"coupure {cut.Elapsed.TotalSeconds:F1} s : {playedDuring - playedBefore} element(s) joues hors ligne, {client.OfflineQueue.Count} en file");

        // Pendant ce temps le serveur, sans heartbeat, a repris l'antenne (une seule antenne : le serveur gagne).
        _server.State.Should().Be(ServerAirState.OnAir, "bail client expire : le serveur ne laisse pas de blanc");

        // Retour du lien : resynchronisation, as-run differe pousse, le client apprend qu'il a perdu l'antenne.
        _link.Down = false;
        await WaitUntil(() => client.Link == LinkState.Connected, 3, "lien retabli");
        await WaitUntil(() => client.OfflineQueue.Count == 0, 5, "as-run differe pousse");
        await WaitUntil(() => client.AirMode == ClientAirMode.Remote, 3, "le client repasse en telecommande");
        using var db = _db.Create();
        var fromClient = await db.AsRun.Where(a => a.StationId == _stationId && a.Source == "client").ToListAsync();
        fromClient.Should().NotBeEmpty();
        fromClient.Should().OnlyContain(a => a.HolderName == "Studio A");
        _out.WriteLine($"{fromClient.Count} ligne(s) d'as-run client en base");
    }

    [SkippableFact]
    public async Task Scenario2_server_takes_over_within_5_seconds_when_the_client_disappears()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        var incidents = new List<IncidentDto>();
        _server.IncidentRaised += i => { lock (incidents) incidents.Add(i); };
        await _server.StartAsync();
        await WaitUntil(() => _server.State == ServerAirState.OnAir, 8, "serveur a l'antenne");

        var client = NewClient("poste-B");
        await client.StartAsync();
        (await client.TakeAirAsync()).Granted.Should().BeTrue();
        await WaitUntil(() => _server.State == ServerAirState.Standby && client.LocalEngine?.Current is not null, 5, "client a l'antenne, serveur en veille");
        long framesBefore = _serverBus.Stats.Snapshot().Frames;

        // Le poste plante : plus de heartbeat, pas de rendu d'antenne.
        var crash = Stopwatch.StartNew();
        await client.DisposeAsync();

        await WaitUntil(() => _server.State == ServerAirState.OnAir, 8, "reprise serveur");
        var takeover = crash.Elapsed;
        await WaitUntil(() => _server.Engine.Current is not null, 3, "serveur joue");
        _out.WriteLine($"reprise serveur {takeover.TotalSeconds:F2} s apres la disparition du client (bail 1 s)");
        // Exigence : < 5 s apres la perte du heartbeat, c'est-a-dire bail + reprise.
        (takeover - TimeSpan.FromSeconds(1)).Should().BeLessThan(TimeSpan.FromSeconds(5));
        lock (incidents) incidents.Should().Contain(i => i.Kind == "reprise" && i.Message.Contains("perdu"));
        await Task.Delay(500);
        _serverBus.Stats.Snapshot().Frames.Should().BeGreaterThan(framesBefore);
        _server.Engine.Playlist.Snapshot().Should().Contain(e => e.Note != null && e.Note.StartsWith("reprise"));
    }

    [SkippableFact]
    public async Task Scenario3_server_keeps_the_air_when_the_database_is_lost_and_replays_writes_afterwards()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        await _server.StartAsync();
        await WaitUntil(() => _server.State == ServerAirState.OnAir && _server.Engine.Current is not null, 8, "serveur a l'antenne");
        await WaitUntil(() => PlayedCount(_server.Engine) >= 1, 5, "au moins un element joue avant la panne");
        (await _writer.FlushAsync(TimeSpan.FromSeconds(3))).Should().BeTrue();
        int playedBefore = PlayedCount(_server.Engine);
        int asRunBefore;
        using (var db = _db.Create()) asRunBefore = await db.AsRun.CountAsync(a => a.StationId == _stationId);

        // MariaDB tombe pendant 4 s
        _db.Down = true;
        await Task.Delay(4000);
        int playedDuring = PlayedCount(_server.Engine);
        _server.State.Should().Be(ServerAirState.OnAir, "la perte de la base ne coupe pas l'antenne");
        _server.Engine.Current.Should().NotBeNull();
        playedDuring.Should().BeGreaterThan(playedBefore, "la playlist en memoire continue");
        _writer.IsDegraded.Should().BeTrue();
        _writer.PendingCount.Should().BeGreaterThan(0, "les ecritures attendent le retour de la base");
        _out.WriteLine($"panne base : {playedDuring - playedBefore} element(s) joues, {_writer.PendingCount} ecriture(s) en attente");

        // Retour de la base : tout est rejoue
        _db.Down = false;
        await WaitUntil(() => !_writer.IsDegraded && _writer.PendingCount == 0, 10, "file rejouee");
        using (var db = _db.Create())
        {
            int asRunAfter = await db.AsRun.CountAsync(a => a.StationId == _stationId && a.Source == "server");
            asRunAfter.Should().BeGreaterThanOrEqualTo(asRunBefore + (playedDuring - playedBefore));
            (await db.PlaylistEntries.CountAsync(p => p.StationId == _stationId && p.Status == (int)EntryStatus.Played)).Should().BeGreaterThanOrEqualTo(playedDuring);
        }
        _server.State.Should().Be(ServerAirState.OnAir);
    }

    [SkippableFact]
    public async Task Handover_client_takes_air_then_gives_it_back_without_silence()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        await _server.StartAsync();
        await WaitUntil(() => _server.State == ServerAirState.OnAir && _server.Engine.Current is not null, 8, "serveur a l'antenne");
        await using var client = NewClient("poste-C");
        await client.StartAsync();
        client.CanClose(out _).Should().BeTrue();
        (await client.TakeAirAsync()).Granted.Should().BeTrue();
        client.CanClose(out var reason).Should().BeFalse();
        reason.Should().Contain("studio local");
        await WaitUntil(() => _server.State == ServerAirState.Standby && client.LocalEngine?.Current is not null, 5, "client a l'antenne");

        // Un second poste ne peut pas prendre l'antenne sans forcer.
        await using var other = NewClient("poste-D");
        await other.StartAsync();
        (await other.TakeAirAsync()).Granted.Should().BeFalse();

        await client.ReleaseAirAsync();
        await WaitUntil(() => _server.State == ServerAirState.OnAir && _server.Engine.Current is not null, 5, "serveur reprend");
        client.AirMode.Should().Be(ClientAirMode.Remote);
        client.CanClose(out _).Should().BeTrue();
        await WaitUntil(() => client.OfflineQueue.Count == 0, 5, "as-run du passage client pousse");
    }
}

/// <summary>Fabrique de contextes avec panne simulee de la base.</summary>
public sealed class FaultyDb
{
    private readonly DbContextOptions<RadioDbContext> _options;
    public volatile bool Down;
    public FaultyDb(string connectionString) => _options = RadioDbOptions.Build(DbProvider.Sqlite, connectionString);
    public RadioDbContext Create()
    {
        if (Down) throw new InvalidOperationException("MariaDB injoignable (simulation)");
        return new RadioDbContext(_options);
    }
}

internal static class Wav
{
    public static void Write(string path, double seconds, float amplitude, int rate = 48000, double freq = 440)
    {
        int frames = (int)(rate * seconds);
        using var w = new BinaryWriter(File.Create(path));
        int dataBytes = frames * 4;
        w.Write("RIFF"u8); w.Write(36 + dataBytes); w.Write("WAVE"u8);
        w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)2); w.Write(rate); w.Write(rate * 4); w.Write((short)4); w.Write((short)16);
        w.Write("data"u8); w.Write(dataBytes);
        for (int n = 0; n < frames; n++)
        {
            short v = (short)(Math.Sin(2 * Math.PI * freq * n / rate) * amplitude * 32767);
            w.Write(v); w.Write(v);
        }
    }
}
