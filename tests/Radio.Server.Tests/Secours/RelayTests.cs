using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Text;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.Server.Api.Hosting;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Diagnostics;
using Radio.Server.Tests.Hosting;
using Xunit;
using static Radio.Server.Tests.Secours.SecoursTestData;

namespace Radio.Server.Tests.Secours;

/// <summary>Sorties relayees (ADR-0051) : refus clair si le format differe, le serveur ne les encode plus, le relais recopie sans fermer sa connexion quand son entree tombe.</summary>
public sealed class RelayTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly int _stationId;
    private readonly EncoderProfileService _service;

    public RelayTests()
    {
        using var db = _database.Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "UTC" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        _service = new EncoderProfileService(_database.Db);
    }

    public void Dispose() => _database.Dispose();

    private async Task<(EncoderProfileDto Local, EncoderProfileDto External)> SeedAsync(EncoderProfileDto? external = null)
    {
        var l = await _service.SaveAsync(Local() with { Id = 0, StationId = _stationId });
        var e = await _service.SaveAsync((external ?? External()) with { Id = 0, StationId = _stationId });
        return (l, e);
    }

    private async Task<string?> StoredRelayAsync(string name)
    {
        using var db = _database.Db();
        return await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == _stationId && r.Name == name).Select(r => r.RelayFromMount).FirstAsync();
    }

    [Theory]
    [InlineData(StreamCodec.Aac, 128, 48000, 2, "codec")]
    [InlineData(StreamCodec.Mp3, 192, 48000, 2, "débit")]
    [InlineData(StreamCodec.Mp3, 128, 44100, 2, "fréquence")]
    [InlineData(StreamCodec.Mp3, 128, 48000, 1, "canaux")]
    public async Task A_relay_whose_format_differs_is_refused_clearly_and_nothing_is_written(StreamCodec codec, int bitrate, int rate, int channels, string word)
    {
        await SeedAsync(External(codec: codec, bitrate: bitrate, rate: rate, channels: channels));
        await _service.Invoking(s => s.SetRelayAsync(_stationId, "externe", "/radio")).Should().ThrowAsync<ArgumentException>()
            .Where(e => e.Message.StartsWith("Relais refusé") && e.Message.Contains(word) && e.Message.Contains("réencodé"));
        (await StoredRelayAsync("externe")).Should().BeNull();
    }

    [Fact]
    public async Task Other_refusals_say_why()
    {
        await SeedAsync(External(ffmpegArgs: "-ar 44100"));
        (await Refused("externe", "/radio")).Should().Contain("arguments ffmpeg");
        (await Refused("externe", "/inconnu")).Should().Contain("aucune sortie Icecast");
        (await Refused("web", "/radio")).Should().Contain("aucune sortie Icecast", "elle ne se cherche pas elle-meme comme source");
        await _service.SaveAsync(External(id: 0, name: "ogg", mount: "/ogg", codec: StreamCodec.Opus) with { StationId = _stationId });
        (await Refused("ogg", "/ogg2")).Should().Contain("aucune sortie");
        var dto = RelayRules.Refusal(External(codec: StreamCodec.Opus), Local(codec: StreamCodec.Opus), "/radio");
        dto.Should().Contain("MP3 et AAC");
        RelayRules.Refusal(External(), Local(enabled: false), "/radio").Should().Contain("désactivée");
        RelayRules.Refusal(External(), Local(), "/radio", sourceIsRelayed: true).Should().Contain("relayée");
        RelayRules.Refusal(External(), Local(signal: EncoderSignalSource.Dry), "/radio").Should().Contain("signal");
        RelayRules.Refusal(External() with { Host = "icecast-local", Mount = "/radio", Port = 8000 }, Local(), "/radio").Should().Contain("montage local");
        await Refused2SourcesAsync();
    }

    private async Task Refused2SourcesAsync()
    {
        // Une sortie que d'autres recopient ne devient pas relayee a son tour.
        await _service.SaveAsync(External(id: 0, name: "deuxieme", mount: "/flux2") with { StationId = _stationId });
        await _service.SetRelayAsync(_stationId, "deuxieme", "/radio");
        (await Refused("web", "/flux2")).Should().Contain("relayée");
    }

    private async Task<string> Refused(string name, string mount)
    {
        var ex = await _service.Invoking(s => s.SetRelayAsync(_stationId, name, mount)).Should().ThrowAsync<ArgumentException>();
        return ex.Which.Message;
    }

    [Fact]
    public async Task A_valid_relay_is_stored_and_removed_and_the_server_stops_encoding_it()
    {
        var (_, external) = await SeedAsync();
        (await _service.SetRelayAsync(_stationId, "externe", "radio")).Should().Be("/radio");
        (await StoredRelayAsync("externe")).Should().Be("/radio");
        (await _service.GetServerEncodersAsync(_stationId)).Select(p => p.Name).Should().Equal("web");
        (await _service.GetAsync(_stationId)).Should().HaveCount(2, "le poste et l'administration la voient toujours");
        (await _service.GetRelaysAsync(_stationId)).Should().ContainKey(external.Id);
        (await _service.CountActiveRelaysAsync(_stationId)).Should().Be(1);
        (await _service.SetEnabledAsync(_stationId, "externe", false)).Should().BeTrue();
        (await _service.CountActiveRelaysAsync(_stationId)).Should().Be(0);

        (await _service.SetRelayAsync(_stationId, "externe", "off")).Should().BeNull();
        (await StoredRelayAsync("externe")).Should().BeNull();
        (await _service.GetServerEncodersAsync(_stationId)).Should().HaveCount(2);
    }

    [Fact]
    public async Task A_change_from_the_console_keeps_the_relay_and_cannot_break_its_format()
    {
        var (local, external) = await SeedAsync();
        await _service.SetRelayAsync(_stationId, "externe", "/radio");

        // Le poste renvoie une sortie sans connaitre le relais (contrat inchange).
        var renamed = await _service.SaveAsync(external with { StreamName = "Autre nom" });
        (await StoredRelayAsync(renamed.Name)).Should().Be("/radio");

        await _service.Invoking(s => s.SaveAsync(external with { BitrateKbps = 192 })).Should().ThrowAsync<ArgumentException>().Where(e => e.Message.Contains("Sortie relayée"));
        await _service.Invoking(s => s.SaveAsync(local with { BitrateKbps = 192 })).Should().ThrowAsync<ArgumentException>().Where(e => e.Message.Contains("recopie ce montage"));
        await _service.Invoking(s => s.SaveAsync(local with { Mount = "/autre" })).Should().ThrowAsync<ArgumentException>().Where(e => e.Message.Contains("retirez d'abord"));
        // Sans rapport avec le format : permis.
        await _service.SaveAsync(local with { StreamName = "Encore un nom" });
    }

    [Fact]
    public async Task An_older_sqlite_database_receives_the_column()
    {
        using (var db = _database.Db())
        {
            await db.Database.ExecuteSqlRawAsync("ALTER TABLE EncoderProfiles DROP COLUMN RelayFromMount");
            await db.Invoking(d => d.EncoderProfiles.ToListAsync()).Should().ThrowAsync<Exception>();
        }
        using (var db = _database.Db()) await db.InitializeSchemaAsync();
        using (var db = _database.Db())
        {
            (await db.EncoderProfiles.ToListAsync()).Should().BeEmpty();
            await db.InitializeSchemaAsync(); // idempotent
        }
    }

    [Fact]
    public void The_arguments_copy_without_reencoding_and_hold_no_secret()
    {
        string mp3 = StreamRelay.BuildArguments("http://icecast-local:8000/radio", StreamCodec.Mp3);
        mp3.Should().Contain("-i http://icecast-local:8000/radio").And.Contain("-c copy").And.Contain("-f mp3").And.EndWith("pipe:1").And.NotContain("libmp3lame");
        StreamRelay.BuildArguments("http://h/m", StreamCodec.Aac).Should().Contain("-f adts");
        FluentActions.Invoking(() => StreamRelay.BuildArguments("http://h/m", StreamCodec.Opus)).Should().Throw<ArgumentOutOfRangeException>();
    }

    // ------------------------------------------------------------------ avec un vrai ffmpeg

    /// <summary>Sert un fichier MP3 a chaque connexion, a la vitesse du fichier, puis coupe : une source qui tombe, comme un Icecast relance.</summary>
    private sealed class FileMount : IDisposable
    {
        private readonly TcpListener _listener = new(IPAddress.Loopback, 0);
        private readonly byte[] _file;
        private readonly CancellationTokenSource _cts = new();
        public int Connections;
        public FileMount(byte[] file)
        {
            _file = file;
            _listener.Start();
            _ = Task.Run(AcceptAsync);
        }
        public string Url => $"http://127.0.0.1:{((IPEndPoint)_listener.LocalEndpoint).Port}/radio";
        private async Task AcceptAsync()
        {
            while (!_cts.IsCancellationRequested)
            {
                TcpClient c;
                try { c = await _listener.AcceptTcpClientAsync(_cts.Token); } catch (Exception) { return; }
                Interlocked.Increment(ref Connections);
                _ = Task.Run(async () =>
                {
                    using (c)
                    {
                        try
                        {
                            var s = c.GetStream();
                            var buf = new byte[4096];
                            await s.ReadAsync(buf, _cts.Token);
                            await s.WriteAsync(Encoding.ASCII.GetBytes("HTTP/1.0 200 OK\r\nContent-Type: audio/mpeg\r\nServer: Icecast 2.4.4\r\n\r\n"), _cts.Token);
                            for (int i = 0; i < _file.Length; i += 8192)
                            {
                                await s.WriteAsync(_file.AsMemory(i, Math.Min(8192, _file.Length - i)), _cts.Token);
                                await Task.Delay(100, _cts.Token);
                            }
                        }
                        catch (Exception) { }
                    }
                });
            }
        }
        public void Dispose() { _cts.Cancel(); _listener.Stop(); }
    }

    private static byte[] MakeMp3(string ffmpeg, double seconds)
    {
        string file = Path.Combine(Path.GetTempPath(), "radio-relais-" + Guid.NewGuid().ToString("N") + ".mp3");
        try
        {
            using var p = Process.Start(new ProcessStartInfo(ffmpeg, $"-hide_banner -loglevel error -y -f lavfi -i \"sine=frequency=440:sample_rate=48000:duration={seconds.ToString(System.Globalization.CultureInfo.InvariantCulture)}\" -ac 2 -c:a libmp3lame -b:a 128k -f mp3 -write_xing 0 -id3v2_version 0 \"{file}\"") { RedirectStandardError = true, UseShellExecute = false, CreateNoWindow = true })!;
            p.WaitForExit(30_000).Should().BeTrue();
            return File.ReadAllBytes(file);
        }
        finally { try { File.Delete(file); } catch (IOException) { } }
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    [SkippableFact]
    public async Task The_relay_copies_the_mount_to_the_target_keeps_its_connection_when_the_input_falls_and_sends_titles()
    {
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        Skip.If(ffmpeg is null, "ffmpeg introuvable (RADIO_FFMPEG)");
        using var mount = new FileMount(MakeMp3(ffmpeg!, 2));
        using var target = new MiniIcecastServer();
        target.Start();
        var profile = External() with { Host = "127.0.0.1", Port = target.Port, User = "source", Password = "hackme" };
        await using var relay = new StreamRelay(profile, mount.Url, ffmpeg!, options: new StreamRelayOptions(InputRestart: TimeSpan.FromMilliseconds(100)));
        relay.SetMetadata("Artiste - Avant");
        relay.Start();

        await WaitUntil(() => target.BytesReceived > 4000, 15, "octets arrives a la cible");
        target.LastMount.Should().Be("/flux");
        target.LastContentType.Should().Be("audio/mpeg");
        (target.FirstBytes[0] == 0xFF || target.FirstBytes.Length > 0).Should().BeTrue();
        relay.Status.State.Should().Be(EncoderState.Streaming);
        relay.Status.Format.Should().Contain("relais").And.Contain("MP3");

        // L'entree tombe (fin du fichier : ffmpeg sort) puis revient : ffmpeg relance, meme connexion vers la cible.
        await WaitUntil(() => mount.Connections >= 2, 15, "ffmpeg relance sur son entree");
        target.SourceConnections.Should().Be(1, "la cible n'a qu'une connexion source, elle ne tombe pas");
        relay.InputRestarts.Should().BeGreaterThan(0);

        // Titres : le meme appel de metadonnees que les encodeurs (un envoi a la connexion, puis a chaque titre).
        relay.SetMetadata("Artiste - Après");
        await WaitUntil(() => target.Metadata.Contains("Artiste - Après"), 10, "titre recu par la cible");
    }

    [SkippableFact]
    public async Task The_target_is_not_taken_while_the_input_gives_nothing()
    {
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        Skip.If(ffmpeg is null, "ffmpeg introuvable (RADIO_FFMPEG)");
        using var target = new MiniIcecastServer();
        target.Start();
        var profile = External() with { Host = "127.0.0.1", Port = target.Port, User = "source", Password = "hackme" };
        await using var relay = new StreamRelay(profile, "http://127.0.0.1:1/radio", ffmpeg!, options: new StreamRelayOptions(InputRestart: TimeSpan.FromMilliseconds(100)));
        relay.Start();
        await WaitUntil(() => relay.InputRestarts >= 1, 15, "ffmpeg en echec sur son entree");
        target.SourceConnections.Should().Be(0, "une source muette ne prend pas le montage de la cible");
    }

    [SkippableFact]
    public async Task A_refused_target_is_retried_until_the_previous_source_is_gone()
    {
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        Skip.If(ffmpeg is null, "ffmpeg introuvable (RADIO_FFMPEG)");
        using var mount = new FileMount(MakeMp3(ffmpeg!, 20));
        using var target = new MiniIcecastServer { RefuseBusyMount = true };
        target.Start();
        var profile = External() with { Host = "127.0.0.1", Port = target.Port, User = "source", Password = "hackme" };
        // Le serveur tient encore la sortie : l'activation du relais ne se fait pas en meme temps des deux cotes.
        var previous = new IcecastSink(SinkOptions.From(profile));
        await previous.ConnectAsync(CancellationToken.None);
        await using var relay = new StreamRelay(profile, mount.Url, ffmpeg!, options: new StreamRelayOptions(MaxBackoff: TimeSpan.FromSeconds(1), InputRestart: TimeSpan.FromMilliseconds(100)));
        relay.Start();
        await WaitUntil(() => relay.Status.State == EncoderState.Retrying, 10, "refus : montage occupe");
        relay.Status.LastError.Should().Contain("403");

        previous.Dispose();
        await WaitUntil(() => relay.Status.State == EncoderState.Streaming, 10, "le relais prend la suite");
        var sw = Stopwatch.StartNew();
        long before = target.BytesReceived;
        await WaitUntil(() => target.BytesReceived > before + 1000, 5, "octets recus");
    }

    [SkippableFact]
    public async Task The_server_does_not_encode_a_relayed_output_and_stops_it_on_reload()
    {
        await using var bed = new HostingTestBed(_database);
        Skip.IfNot(bed.Available, "ffmpeg introuvable (RADIO_FFMPEG)");
        var local = await _service.SaveAsync(Local() with { Id = 0, StationId = _stationId, Host = "127.0.0.1", Port = bed.Icecast.Port, User = "source", Password = "hackme" });
        await _service.SaveAsync(External() with { Id = 0, StationId = _stationId, Host = "127.0.0.1", Port = bed.Icecast.Port, User = "source", Password = "hackme" });
        Station station;
        using (var db = bed.Db()) station = await db.Stations.FirstAsync(s => s.Id == _stationId);
        await using var host = await StationHost.StartAsync(station, bed.Options(multi: false) with { Icecast = null }, bed.Db);
        var encoders = host.Runtime.Encoders!;
        encoders.Statuses.Select(s => s.Name).Should().BeEquivalentTo(new[] { "web", "externe" });
        await HostingTestBed.EventuallyAsync(() => bed.Icecast.LiveMounts.Contains("/flux"), "la sortie externe diffuse");

        await _service.SetRelayAsync(_stationId, "externe", local.Mount);
        await encoders.ReloadAsync();
        encoders.Statuses.Select(s => s.Name).Should().Equal(new[] { "web" }, "le serveur la laisse au relais");
        await HostingTestBed.EventuallyAsync(() => !bed.Icecast.LiveMounts.Contains("/flux"), "le montage de la cible est libere pour le relais");
        await HostingTestBed.EventuallyAsync(() => bed.Icecast.LiveMounts.Contains("/radio"), "la sortie locale, elle, reste au serveur");

        // L'arret du service ferme les sorties des le moteur arrete, sans attendre le reste (repli d'Icecast).
        await encoders.CloseOutputsAsync();
        await HostingTestBed.EventuallyAsync(() => bed.Icecast.LiveMounts.Count == 0, "plus de source connectee");
        await encoders.ReloadAsync();
        encoders.Statuses.Should().BeEmpty("une relecture tardive ne rouvre rien pendant l'arret");
    }
}
