using System.Collections.Concurrent;
using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Diagnostics;
using Radio.Server.Encoders.Processing;
using Xunit;

namespace Radio.Tests.Encoders;

/// <summary>
/// Incident du 2026-10-06 (complement ADR-0013 du 2026-10-08) : au bout de 53 h 22 min de service, le flux Icecast et le logger d'antenne ont
/// cesse de recevoir du son au meme instant, sans un mot. Cause : « (maintenant - depart) * 48000 / Stopwatch.Frequency » deborde un long
/// quand Stopwatch.Frequency vaut 10^9 (Linux). Regression de la cause, puis chiens de garde : flux bloque relance, fermeture par le serveur
/// detectee, titres refuses verifies, logger bloque relance, prise du routeur saturee signalee.
/// </summary>
public sealed class OutputWatchdogTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private static readonly string? Ffmpeg = FfmpegDecoderFactory.Locate();
    private const long LinuxFrequency = 1_000_000_000;
    /// <summary>Instant du debordement de l'ancien calcul sous Linux : 2^63 / 48000 ns = 192 153,58 s (53 h 22 min 33 s).</summary>
    private static readonly TimeSpan OverflowUptime = TimeSpan.FromSeconds(long.MaxValue / 48000 / (double)LinuxFrequency);
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-watchdog-" + Guid.NewGuid().ToString("N"));

    public void Dispose() { try { Directory.Delete(_root, true); } catch (Exception) { } }

    private static EncoderProfileDto Profile(int port, MetadataMode metadata = MetadataMode.Immediate, string mount = "/live")
        => new(1, 1, "icecast", true, StreamServerKind.Icecast2, "127.0.0.1", port, mount, "source", "hackme", StreamCodec.Mp3, 96, 48000, 2, "Radio Test", null, null, null, false, metadata, 0, null, null);

    private static async Task<bool> WaitAsync(Func<bool> condition, double seconds)
    {
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed.TotalSeconds < seconds)
        {
            if (condition()) return true;
            await Task.Delay(50);
        }
        return condition();
    }

    /// <summary>Horloge en nanosecondes (comme Stopwatch sous Linux) qu'on peut avancer d'un coup : 53 h de service en un instant.</summary>
    private sealed class JumpClock
    {
        private readonly Stopwatch _sw = Stopwatch.StartNew();
        private long _offsetNs;
        public JumpClock() => Clock = new MonotonicClock(() => 5_000_000_000L + _sw.Elapsed.Ticks * 100 + Interlocked.Read(ref _offsetNs), LinuxFrequency);
        public MonotonicClock Clock { get; }
        public void Jump(TimeSpan by) => Interlocked.Add(ref _offsetNs, by.Ticks * 100);
    }

    /// <summary>
    /// Sinus rendu au rythme reel, comme la prise du routeur (au plus 4 s d'avance gardees) ; gele : vivant mais plus rien a lire, comme une
    /// prise dont le lecteur ne recoit plus rien.
    /// </summary>
    private sealed class PacedToneSource : IPcmSource
    {
        private readonly Stopwatch _sw = Stopwatch.StartNew();
        private readonly TonePcmSource _tone = new(Fmt);
        private long _consumed;
        public volatile bool Frozen;
        public AudioFormat Format => Fmt;
        public bool IsLive => true;

        public int Read(Span<float> destination)
        {
            long produced = (long)(_sw.Elapsed.TotalSeconds * Fmt.SampleRate);
            if (produced - _consumed > 4L * Fmt.SampleRate) _consumed = produced - 4L * Fmt.SampleRate;
            if (Frozen) { _consumed = produced; return 0; }
            int frames = (int)Math.Min(destination.Length / Fmt.Channels, produced - _consumed);
            if (frames <= 0) return 0;
            _consumed += frames;
            return _tone.Read(destination[..(frames * Fmt.Channels)]);
        }
    }

    /// <summary>Source vivante qui ne rend jamais rien : la pompe n'ecrit rien, FFmpeg ne produit rien (le flux est muet sur le reseau).</summary>
    private sealed class StarvedSource : IPcmSource
    {
        public AudioFormat Format => Fmt;
        public bool IsLive => true;
        public int Read(Span<float> destination) => 0;
    }

    /// <summary>Faux serveur : la premiere connexion n'avale plus rien (ecriture suspendue pour toujours), les suivantes comptent les octets.</summary>
    private sealed class FakeSink : IStreamSink
    {
        private readonly Func<bool> _hangOnConnect;
        private bool _hang;
        private long _bytes;
        public FakeSink(Func<bool> hangOnConnect) => _hangOnConnect = hangOnConnect;
        public long Bytes => Interlocked.Read(ref _bytes);
        public string Target => "fake://serveur/live";
        public bool IsConnected => true;
        public Task<string> Closed { get; } = new TaskCompletionSource<string>().Task;
        public Task ConnectAsync(CancellationToken ct) { _hang = _hangOnConnect(); return Task.CompletedTask; }
        public async Task WriteAsync(ReadOnlyMemory<byte> data, CancellationToken ct)
        {
            if (_hang) await Task.Delay(Timeout.Infinite, ct);
            Interlocked.Add(ref _bytes, data.Length);
        }
        public Task UpdateMetadataAsync(string song, CancellationToken ct) => Task.CompletedTask;
        public void Dispose() { }
    }

    // ------------------------------------------------------------------ cause : debordement a 53 h 22 min

    [Fact]
    public void Tick_conversions_do_not_overflow_after_53_hours_on_a_nanosecond_clock()
    {
        long uptime = 192_155L * LinuxFrequency; // service demarre le 03/10 a 23:07:15, flux mort le 06/10 vers 04:29:50
        long old = unchecked(uptime * 48000 / LinuxFrequency);
        old.Should().BeNegative("l'ancien calcul de la pompe deborde : trames dues negatives, plus rien n'est lu ni ecrit");
        MonotonicClock.Scale(uptime, 48000, LinuxFrequency).Should().Be(192_155L * 48000);
        OverflowUptime.TotalHours.Should().BeApproximately(53.376, 0.001, "53 h 22 min 33 s, la duree de l'incident");

        // L'octet pres : l'FFmpeg gele avait lu 73 783 898 791 octets = 192 146 s de f32 stereo 48 kHz, juste avant le debordement.
        (73_783_898_791L / (48000.0 * 2 * 4)).Should().BeApproximately(192_146, 1).And.BeLessThan(OverflowUptime.TotalSeconds);

        // Dix ans de service, en trames et en millisecondes, au tick pres ; secondes negatives (horloge reculee) rendues negatives.
        long tenYears = 10L * 365 * 86_400 * LinuxFrequency + 123_456_789;
        MonotonicClock.Scale(tenYears, 48000, LinuxFrequency).Should().Be(10L * 365 * 86_400 * 48000 + 123_456_789L * 48000 / LinuxFrequency);
        MonotonicClock.Scale(tenYears, 1000, LinuxFrequency).Should().Be(10L * 365 * 86_400 * 1000 + 123);
        MonotonicClock.Scale(-2 * LinuxFrequency, 48000, LinuxFrequency).Should().Be(-96_000);
        new MonotonicClock(() => 0, LinuxFrequency).TicksFor(TimeSpan.FromSeconds(5)).Should().Be(5 * LinuxFrequency);
    }

    [Fact]
    public async Task Pump_keeps_feeding_ffmpeg_past_53_hours_of_uptime()
    {
        // Regression de la cause, sans FFmpeg : la pompe commune (flux et logger) continue d'ecrire apres 53 h 22 min.
        var clock = new JumpClock();
        long written = 0;
        using var pump = new PcmPump("test", new PacedToneSource(), pcm => Interlocked.Add(ref written, pcm.Length), readFrames: 3840, silenceFrames: 960, sleepMs: 10, clock.Clock);
        pump.Start();
        (await WaitAsync(() => Interlocked.Read(ref written) > 0, 5)).Should().BeTrue();

        clock.Jump(OverflowUptime - TimeSpan.FromSeconds(1));
        await Task.Delay(300);
        clock.Jump(TimeSpan.FromSeconds(10)); // au-dela du debordement : l'ancien calcul rendait des trames dues negatives
        long before = Interlocked.Read(ref written);
        await Task.Delay(1000);
        long fedBytes = Interlocked.Read(ref written) - before;
        fedBytes.Should().BeGreaterThan((long)(0.6 * 48000 * 2 * 4), "le son continue d'arriver au rythme reel apres 53 h 22 min");
        pump.Resyncs.Should().Be(0, "aucune relance : la pompe n'a jamais cale");
    }

    [SkippableFact]
    public async Task Encoder_keeps_streaming_past_53_hours_of_uptime_without_any_watchdog_help()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        // Le scenario de l'incident de bout en bout : vrai FFmpeg, mini Icecast, horloge Linux avancee de 53 h 22 min, chien de garde coupe.
        using var server = new MiniIcecastServer();
        server.Start();
        var clock = new JumpClock();
        await using var enc = new StreamEncoder(Profile(server.Port, MetadataMode.Off), Ffmpeg!, new PacedToneSource(),
            options: new StreamEncoderOptions(ConnectTimeout: TimeSpan.FromSeconds(3), StallTimeout: TimeSpan.Zero, Clock: clock.Clock));
        enc.Start();
        (await WaitAsync(() => server.BytesReceived > 5000, 10)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError}");

        clock.Jump(OverflowUptime + TimeSpan.FromSeconds(5));
        long fed = enc.PcmBytesFed, received = server.BytesReceived;
        await Task.Delay(2500);
        (enc.PcmBytesFed - fed).Should().BeGreaterThan(48000L * 2 * 4, "FFmpeg reste alimente (plus d'une seconde de son en 2,5 s)");
        (server.BytesReceived - received).Should().BeGreaterThan(12_000, "le flux continue d'arriver au serveur (96 kb/s)");
        enc.Status.State.Should().Be(EncoderState.Streaming);
        enc.Status.Restarts.Should().Be(0);
    }

    [SkippableFact]
    public async Task Audio_logger_keeps_writing_past_53_hours_of_uptime()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        var clock = new JumpClock();
        var opt = new AudioLoggerOptions(_root, "RADIO", StreamCodec.Mp3, 64, RetentionDays: 7, MinFreeBytes: 0, StallTimeout: TimeSpan.Zero, Clock: clock.Clock);
        await using var logger = new AudioLogger(opt, Ffmpeg!, new PacedToneSource());
        logger.Start();
        (await WaitAsync(() => logger.Status.BytesWritten > 2000, 10)).Should().BeTrue();
        clock.Jump(OverflowUptime + TimeSpan.FromSeconds(5));
        long before = logger.Status.BytesWritten;
        await Task.Delay(2500);
        (logger.Status.BytesWritten - before).Should().BeGreaterThan(8000, "le fichier de l'heure grossit encore (64 kb/s = 8 ko/s)");
    }

    // ------------------------------------------------------------------ chien de garde des encodeurs

    [SkippableFact]
    public async Task Stalled_stream_is_detected_restarted_with_a_new_connection_and_counted()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        int connections = 0;
        var sinks = new ConcurrentQueue<FakeSink>();
        IStreamSink Factory() { var s = new FakeSink(() => Interlocked.Increment(ref connections) == 1); sinks.Enqueue(s); return s; }
        var statuses = new ConcurrentQueue<EncoderStatusDto>();
        await using var enc = new StreamEncoder(Profile(0, MetadataMode.Off), Ffmpeg!, new TonePcmSource(Fmt), Factory,
            new StreamEncoderOptions(StallTimeout: TimeSpan.FromSeconds(1), WatchdogPeriod: TimeSpan.FromMilliseconds(200)));
        enc.StatusChanged += statuses.Enqueue;
        enc.Start();

        // Premier serveur : connecte, mais plus aucun octet ne part (comme un flux dont FFmpeg ne recoit plus rien) -> BLOQUÉ, relance.
        (await WaitAsync(() => enc.Restarts >= 1, 10)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError}");
        var stalled = statuses.First(s => s.LastError?.Contains("BLOQUÉ") == true);
        stalled.State.Should().Be(EncoderState.Retrying, "l'hote leve l'incident « flux coupé » sur ce passage");
        stalled.LastError.Should().Contain("aucun octet envoyé").And.Contain("relance n° 1");
        stalled.StalledSeconds.Should().BeGreaterThanOrEqualTo(1);
        stalled.Restarts.Should().Be(1);

        // Nouvelle connexion, nouvel FFmpeg : le flux repart et le blocage s'efface.
        (await WaitAsync(() => enc.Status is { State: EncoderState.Streaming, StalledSeconds: null } && sinks.Last().Bytes > 5000, 10))
            .Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError} {enc.Status.StalledSeconds}");
        Volatile.Read(ref connections).Should().Be(2);
        enc.Status.Restarts.Should().Be(1, "une seule relance a suffi");
    }

    [SkippableFact]
    public async Task Ffmpeg_starved_by_its_pump_is_detected_even_when_nothing_is_connected()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        // Serveur injoignable (port ferme) et source vivante qui ne rend plus rien : FFmpeg n'est plus alimente -> incident, relance.
        var incidents = new ConcurrentQueue<string>();
        await using var enc = new StreamEncoder(Profile(1, MetadataMode.Off), Ffmpeg!, new StarvedSource(),
            options: new StreamEncoderOptions(ConnectTimeout: TimeSpan.FromSeconds(1), StallTimeout: TimeSpan.FromSeconds(1), WatchdogPeriod: TimeSpan.FromMilliseconds(200)));
        enc.Incident += incidents.Enqueue;
        enc.Start();
        (await WaitAsync(() => enc.Restarts >= 1 && !incidents.IsEmpty, 10)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError}");
        incidents.First().Should().Contain("icecast").And.Contain("BLOQUÉ").And.Contain("FFmpeg n'est plus alimenté");
        await Task.Delay(2500);
        incidents.Should().ContainSingle("un seul incident par blocage, les relances suivantes sont espacees et silencieuses");
    }

    [SkippableFact]
    public async Task Server_closing_a_silent_source_is_detected_and_the_encoder_reconnects()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        // Le cas du 06/10 : Icecast deconnecte une source muette (« socket timeout ») ; sans rien a ecrire, l'encodeur ne le voyait jamais
        // (socket en CLOSE-WAIT deux jours). Chien de garde des octets coupe : seule la detection de la fermeture agit.
        using var server = new MiniIcecastServer { SourceTimeout = TimeSpan.FromMilliseconds(800) };
        server.Start();
        var statuses = new ConcurrentQueue<EncoderStatusDto>();
        await using var enc = new StreamEncoder(Profile(server.Port, MetadataMode.Off), Ffmpeg!, new StarvedSource(),
            options: new StreamEncoderOptions(ConnectTimeout: TimeSpan.FromSeconds(3), MaxBackoff: TimeSpan.FromSeconds(2), StallTimeout: TimeSpan.Zero, FirstBytesTimeout: TimeSpan.FromMilliseconds(100)));
        enc.StatusChanged += statuses.Enqueue;
        enc.Start();
        (await WaitAsync(() => server.SourceConnections >= 2, 8)).Should().BeTrue($"reconnexion attendue ; statut {enc.Status.State} {enc.Status.LastError}");
        server.BytesReceived.Should().Be(0, "rien n'a jamais ete ecrit : la fermeture est vue par la lecture en attente, pas par une ecriture");
        statuses.Should().Contain(s => s.State == EncoderState.Retrying && s.LastError != null && (s.LastError.Contains("fermé la connexion source") || s.LastError.Contains("connexion source interrompue")));
        enc.Status.Reconnects.Should().BeGreaterThanOrEqualTo(1);
    }

    [SkippableFact]
    public async Task Titles_refused_for_a_source_the_server_forgot_trigger_a_reconnect()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        // Le seul symptome au journal pendant deux jours : « metadonnees refusees (HTTP 400) », Icecast disant « metadata on non-existent source ».
        using var server = new MiniIcecastServer { RejectMetadataWithoutSource = true };
        server.Start();
        await using var enc = new StreamEncoder(Profile(server.Port), Ffmpeg!, new TonePcmSource(Fmt), options: new StreamEncoderOptions(ConnectTimeout: TimeSpan.FromSeconds(3)));
        enc.Start();
        (await WaitAsync(() => enc.Status.State == EncoderState.Streaming && server.BytesReceived > 5000, 10)).Should().BeTrue();
        enc.SetMetadata("Avant");
        (await WaitAsync(() => server.Metadata.Contains("Avant"), 5)).Should().BeTrue("source connue : titre accepte");

        server.ForgetSources(); // le serveur ne connait plus la source, la connexion reste ouverte
        enc.SetMetadata("Après l'oubli");
        (await WaitAsync(() => server.SourceConnections == 2, 8)).Should().BeTrue($"reconnexion attendue ; statut {enc.Status.State} {enc.Status.LastError}");
        (await WaitAsync(() => server.Metadata.Contains("Après l'oubli"), 8)).Should().BeTrue("le titre est renvoye apres la reconnexion");
        enc.Status.Reconnects.Should().Be(1);
        enc.Status.State.Should().Be(EncoderState.Streaming);
    }

    // ------------------------------------------------------------------ chien de garde du logger d'antenne

    [SkippableFact]
    public async Task Logger_whose_hour_file_stops_growing_raises_an_incident_restarts_and_recovers()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        var source = new PacedToneSource();
        var incidents = new ConcurrentQueue<string>();
        var opt = new AudioLoggerOptions(_root, "RADIO", StreamCodec.Mp3, 64, RetentionDays: 7, MinFreeBytes: 0,
            StallTimeout: TimeSpan.FromSeconds(1), WatchdogPeriod: TimeSpan.FromMilliseconds(200));
        await using var logger = new AudioLogger(opt, Ffmpeg!, source);
        logger.Incident += incidents.Enqueue;
        logger.Start();
        (await WaitAsync(() => logger.Status.BytesWritten > 2000, 10)).Should().BeTrue();
        AudioLogger.Health(logger.Status).Status.Should().Be(HealthStatus.Ok);

        source.Frozen = true; // la prise ne rend plus rien : le fichier de l'heure n'avance plus (les fichiers de 0 octet du 06/10)
        (await WaitAsync(() => logger.Restarts >= 1 && logger.Status.StalledSeconds is not null, 10)).Should().BeTrue($"etat {logger.Status.LastError}");
        incidents.Should().ContainSingle(i => i.Contains("BLOQUÉ")).Which.Should().Contain("n'avance plus").And.Contain("relance n° 1");
        var (health, message) = AudioLogger.Health(logger.Status);
        health.Should().Be(HealthStatus.Degraded);
        message.Should().StartWith("BLOQUÉ (").And.Contain("immobile depuis");

        source.Frozen = false;
        (await WaitAsync(() => logger.Status.StalledSeconds is null, 10)).Should().BeTrue("le fichier avance de nouveau");
        incidents.Should().Contain(i => i.StartsWith("Logger d'antenne rétabli"));
        AudioLogger.Health(logger.Status).Status.Should().Be(HealthStatus.Ok);
        incidents.Count(i => i.Contains("BLOQUÉ")).Should().Be(1, "un incident par blocage, pas un par relance");
    }

    // ------------------------------------------------------------------ pompe, routeur, sante

    [Fact]
    public async Task Pump_thread_stuck_in_a_write_is_replaced_and_the_old_one_never_reads_again()
    {
        var clock = new JumpClock();
        using var release = new ManualResetEventSlim(false);
        int stuckThread = -1, writesFromStuck = 0;
        long written = 0;
        void Write(ReadOnlySpan<byte> pcm)
        {
            int id = Environment.CurrentManagedThreadId;
            if (Interlocked.CompareExchange(ref stuckThread, id, -1) == -1) { release.Wait(); return; } // premiere ecriture : coincee (tube plein)
            if (id == Volatile.Read(ref stuckThread)) Interlocked.Increment(ref writesFromStuck);
            Interlocked.Add(ref written, pcm.Length);
        }
        using var pump = new PcmPump("test", new PacedToneSource(), Write, readFrames: 3840, silenceFrames: 960, sleepMs: 10, clock.Clock);
        pump.Start();
        (await WaitAsync(() => pump.BeatAgeMs > 400, 5)).Should().BeTrue("le thread de pompe ne tourne plus");
        pump.ReplaceThread();
        (await WaitAsync(() => Interlocked.Read(ref written) > 48000 * 2 * 4 / 10, 5)).Should().BeTrue("le nouveau thread alimente de nouveau");
        pump.BeatAgeMs.Should().BeLessThan(400);
        release.Set();
        await Task.Delay(200);
        writesFromStuck.Should().Be(0, "l'ancien thread se reveille, voit qu'il est remplace et sort sans lire ni ecrire");
    }

    [Fact]
    public void Router_output_whose_reader_stops_reports_the_overflow_and_its_end()
    {
        using var router = new SignalRouter(new StarvedSource(), new SignalRouterOptions(OutputRingSeconds: 0.5));
        using var output = router.Subscribe(EncoderSignalSource.Processed, "icecast");
        router.OpenOutputsForTests(); // les blocs du test sont muets : comme apres l'attente bornee du premier son
        output.Name.Should().Be("icecast");
        router.Outputs.Should().ContainSingle().Which.Should().BeSameAs(output);
        var block = new float[480 * 2];
        for (int i = 0; i < 100; i++) router.ProcessForTests(block); // 1 s sans lecteur : anneau de 0,5 s plein
        output.IsOverflowing.Should().BeTrue();
        output.OverflowEpisodes.Should().Be(1);
        output.DroppedFrames.Should().BeGreaterThan(0);

        var buf = new float[48000 * 2];
        while (output.Read(buf) > 0) { }
        output.ConsumerIdleMs.Should().BeLessThan(1000);
        router.ProcessForTests(block);
        output.IsOverflowing.Should().BeFalse("le lecteur a vide l'anneau : fin de l'episode");
        output.OverflowEpisodes.Should().Be(1);
    }

    [Fact]
    public void Logger_problems_are_written_for_health_and_the_onair_line()
    {
        var logger = new AudioLoggerStatusDto(true, "/var/lib/radio-server/logger/RADIO/2026-10-06/05.mp3", DateTime.UtcNow, 0, 10, 1L << 40, null, 1, 12);
        AudioLogger.Problem(logger).Should().Be("BLOQUÉ (05.mp3 immobile depuis 12 s, relance n° 1)");
        AudioLogger.Health(logger with { StalledSeconds = null }).Should().Be((HealthStatus.Ok, "enregistre"));
        AudioLogger.Health(logger with { StalledSeconds = null, IsRecording = false, LastError = "Logger d'antenne suspendu : 900 Mo libres" }).Status.Should().Be(HealthStatus.Degraded);
    }
}
