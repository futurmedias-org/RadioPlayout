using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.FakeStereoTool;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Processing;
using Xunit;

namespace Radio.Tests.Encoders;

/// <summary>
/// Retour du serveur (ADR-0051, complement du 2026-11-05) : le retard commun du routeur laissait 2 s de silence aux encodeurs, et la source, connectee
/// aussitot, ramenait les auditeurs sur ce silence (fallback-override). Une sortie ne prend le montage qu'une fois qu'elle a du vrai son a envoyer :
/// jamais de silence fabrique a la connexion, jamais de retard pour le moteur, jamais d'attente sans fin.
/// </summary>
public sealed class OutputFirstSoundTests
{
    private const int Sr = 48000;
    private static readonly string? Ffmpeg = FfmpegDecoderFactory.Locate();

    private static EncoderProfileDto Profile()
        => new(1, 1, "web", true, StreamServerKind.Icecast2, "127.0.0.1", 8000, "/radio", "source", "hackme", StreamCodec.Mp3, 96, Sr, 2, "Ma radio", null, null, null, false, MetadataMode.Off, 0, null, null);

    /// <summary>Faux serveur : l'instant de la connexion et tous les octets recus.</summary>
    private sealed class RecordingSink : IStreamSink
    {
        private readonly MemoryStream _bytes = new();
        private long _connectedTicks;
        public string Target => "fake://serveur/radio";
        public bool IsConnected => Connected;
        public bool Connected => Volatile.Read(ref _connectedTicks) != 0;
        public long ConnectedTicks => Volatile.Read(ref _connectedTicks);
        public Task<string> Closed { get; } = new TaskCompletionSource<string>().Task;
        public long Length { get { lock (_bytes) return _bytes.Length; } }
        public byte[] Bytes() { lock (_bytes) return _bytes.ToArray(); }
        public Task ConnectAsync(CancellationToken ct) { Volatile.Write(ref _connectedTicks, Stopwatch.GetTimestamp()); return Task.CompletedTask; }
        public Task WriteAsync(ReadOnlyMemory<byte> data, CancellationToken ct) { lock (_bytes) _bytes.Write(data.Span); return Task.CompletedTask; }
        public Task UpdateMetadataAsync(string song, CancellationToken ct) => Task.CompletedTask;
        public void Dispose() { }
    }

    private static async Task<bool> WaitAsync(Func<bool> condition, double seconds)
    {
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed.TotalSeconds < seconds)
        {
            if (condition()) return true;
            await Task.Delay(20);
        }
        return condition();
    }

    /// <summary>Le MP3 recu, decode par FFmpeg : canal gauche.</summary>
    private static async Task<float[]> DecodeAsync(byte[] mp3)
    {
        string path = Path.Combine(Path.GetTempPath(), "radio-premier-son-" + Guid.NewGuid().ToString("N") + ".mp3");
        await File.WriteAllBytesAsync(path, mp3);
        try
        {
            using var p = Process.Start(new ProcessStartInfo(Ffmpeg!, $"-hide_banner -loglevel error -f mp3 -i \"{path}\" -f f32le -ac 2 -ar {Sr} pipe:1")
            {
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                UseShellExecute = false,
                CreateNoWindow = true,
            })!;
            _ = p.StandardError.ReadToEndAsync();
            using var pcm = new MemoryStream();
            await p.StandardOutput.BaseStream.CopyToAsync(pcm);
            await p.WaitForExitAsync();
            var bytes = pcm.ToArray();
            var left = new float[bytes.Length / 8];
            for (int i = 0; i < left.Length; i++) left[i] = BitConverter.ToSingle(bytes, i * 8);
            return left;
        }
        finally { try { File.Delete(path); } catch (Exception) { } }
    }

    /// <summary>Duree du silence en tete, par fenetres de 10 ms sous −60 dBFS (RMS).</summary>
    private static double LeadingSilenceSeconds(float[] left)
    {
        const int window = Sr / 100;
        int silent = 0;
        for (int start = 0; start + window <= left.Length; start += window, silent++)
        {
            double sum = 0;
            for (int i = start; i < start + window; i++) sum += left[i] * left[i];
            if (Math.Sqrt(sum / window) > 0.001) break;
        }
        return silent * 0.01;
    }

    // ------------------------------------------------------------------ routeur, en temps simule

    [Fact]
    public async Task Nothing_reaches_the_outputs_before_the_delayed_sound_and_the_first_frame_served_is_the_first_of_the_bus()
    {
        await using var chain = new SimulatedStereoToolChain(ClockedTestSource.Sample, _ => new FakeProcessingSettings(2400, 0.5f), new StereoToolEngineOptions(RecheckEveryMs: 0), outputDelayMs: 2000);
        var p = new List<float>();
        var d = new List<float>();
        void Collect(float[] pb, int pn, float[] db, int dn) { p.AddRange(pb.AsSpan(0, pn).ToArray()); d.AddRange(db.AsSpan(0, dn).ToArray()); }

        chain.Run(1.95, onOutput: Collect);
        p.Should().BeEmpty("2 s de retard : aucune trame de silence fabriquée pour la sortie « traité »");
        d.Should().BeEmpty("ni pour la sortie « brut »");

        chain.Run(0.5, onOutput: Collect);
        p.Should().NotBeEmpty("le son arrive au bout du retard");
        d.Count.Should().BeInRange(2 * Sr * 40 / 100, 2 * Sr * 55 / 100, "les trames du bus depuis son début, sans en sauter");
        d[0].Should().Be(ClockedTestSource.Sample(0), "la première trame servie est la première du bus");
        d[1].Should().Be(0.8f * ClockedTestSource.Sample(0));
        d[2000].Should().Be(ClockedTestSource.Sample(1000));
    }

    [Fact]
    public async Task A_silent_bus_is_held_back_and_the_first_sound_opens_the_outputs()
    {
        // Le moteur met du temps a rendre du son (decodage, verrou d'antenne) : le silence du bus n'est pas non plus du « vrai son ».
        const long soundAt = 3 * Sr;
        await using var chain = new SimulatedStereoToolChain(n => n < soundAt ? 0f : ClockedTestSource.Sample(n), _ => new FakeProcessingSettings(2400, 0.5f), new StereoToolEngineOptions(RecheckEveryMs: 0), outputDelayMs: 500);
        var d = new List<float>();
        chain.Run(3.4, onOutput: (_, _, db, dn) => d.AddRange(db.AsSpan(0, dn).ToArray()));
        d.Should().BeEmpty("le bus se tait encore, retard compris");

        chain.Run(0.3, onOutput: (_, _, db, dn) => d.AddRange(db.AsSpan(0, dn).ToArray()));
        d.Should().NotBeEmpty("le premier son du bus, au bout du retard");
        d[0].Should().NotBe(0f);
        d.Take(2 * Sr / 100).Max(Math.Abs).Should().BeGreaterThan(0.01f, "du son dès le premier bloc servi");
    }

    [Fact]
    public async Task A_missing_or_late_stereo_tool_does_not_hold_the_outputs_back()
    {
        var settings = new StereoToolEngineOptions(RecheckEveryMs: 0);
        await using (var absent = new SimulatedStereoToolChain(ClockedTestSource.Sample, _ => new FakeProcessingSettings(2400, 0.5f), settings, outputDelayMs: 1000))
        {
            absent.Engine.Configure(new StereoToolLaunch(Path.Combine(Path.GetTempPath(), "absent-" + Guid.NewGuid().ToString("N"), "stereo_tool_cmd"), null, null, 0));
            int served = 0;
            absent.Run(1.5, onOutput: (_, pn, _, _) => served += pn);
            absent.Engine.Status.State.Should().Be(ProcessingState.Failsafe, "binaire absent");
            served.Should().BeGreaterThan(Sr / 2, "le brut part au bout du retard, sans Stereo Tool");
        }

        await using var late = new SimulatedStereoToolChain(ClockedTestSource.Sample, _ => new FakeProcessingSettings(2400, 0.5f), settings, outputDelayMs: 1000);
        late.Run(0.1);
        late.Current.Should().NotBeNull();
        late.Current!.PauseReading = true; // lancé, mais il ne lit plus rien et ne rend plus rien
        int fromLate = 0;
        late.Run(1.4, onOutput: (_, pn, _, _) => fromLate += pn);
        late.Engine.Status.State.Should().BeOneOf(new[] { ProcessingState.Starting, ProcessingState.Failsafe }, "pas de traité à servir");
        late.Router.OutputsOpen.Should().BeTrue();
        fromLate.Should().BeGreaterThan(Sr / 2, "le brut part au bout du retard, Stereo Tool suivra");
    }

    [Fact]
    public async Task An_output_added_later_does_not_wait_and_the_bounded_wait_opens_the_outputs_for_good()
    {
        // Le son est deja la : une sortie ajoutee a chaud demarre tout de suite.
        using (var router = new SignalRouter(new SilentSource()))
        {
            var block = new float[480 * 2];
            for (int i = 0; i < block.Length; i++) block[i] = ClockedTestSource.Sample(i);
            router.ProcessForTests(block);
            router.OutputsOpen.Should().BeTrue("retard nul et du son dans le bloc");
            using var added = router.Subscribe(EncoderSignalSource.Processed, "ajoutee");
            added.WaitForSoundAsync(default).IsCompleted.Should().BeTrue();
        }

        // Le bus se tait : la premiere attente finit par ouvrir les prises, les suivantes n'attendent plus (station en veille, sortie modifiee).
        using var quiet = new SignalRouter(new SilentSource(), new SignalRouterOptions(FirstSoundGraceMs: 150));
        using var first = quiet.Subscribe(EncoderSignalSource.Processed, "premiere");
        quiet.OutputsOpen.Should().BeFalse();
        var waited = Stopwatch.StartNew();
        await first.WaitForSoundAsync(default);
        waited.ElapsedMilliseconds.Should().BeGreaterThanOrEqualTo(140);
        quiet.OutputsOpen.Should().BeTrue();
        using var second = quiet.Subscribe(EncoderSignalSource.Processed, "seconde");
        second.WaitForSoundAsync(default).IsCompleted.Should().BeTrue();

        var silence = new float[480 * 2];
        quiet.ProcessForTests(silence);
        var buf = new float[480 * 2];
        second.Read(buf).Should().Be(silence.Length, "ouvertes, les prises reçoivent le silence du bus : le flux reste vivant");
    }

    // ------------------------------------------------------------------ vrai FFmpeg, faux serveur

    [SkippableFact]
    public async Task Without_any_sound_the_output_still_takes_its_mount_after_the_bounded_wait()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var router = new SignalRouter(new SilentSource(), new SignalRouterOptions(FirstSoundGraceMs: 500));
        router.OutputDelayFrames = Sr / 2;
        router.Start();
        using var output = router.Subscribe(EncoderSignalSource.Processed, "web");
        var sink = new RecordingSink();
        await using var enc = new StreamEncoder(Profile(), Ffmpeg!, output, () => sink, new StreamEncoderOptions(StallTimeout: TimeSpan.Zero));

        var sw = Stopwatch.StartNew();
        enc.Start();
        await Task.Delay(600);
        sink.Connected.Should().BeFalse("le délai borné n'est pas écoulé");
        (await WaitAsync(() => sink.Connected, 10)).Should().BeTrue($"une sortie ne reste jamais muette à cause de l'attente ; statut {enc.Status.State} {enc.Status.LastError}");
        sw.Elapsed.TotalSeconds.Should().BeGreaterThanOrEqualTo(0.95, "retard de 0,5 s + 0,5 s de délai");
        (await WaitAsync(() => enc.Status.State == EncoderState.Streaming && sink.Length > 4000, 10)).Should().BeTrue("le flux vit, en silence, comme avant");
        router.OutputsOpen.Should().BeTrue();
    }

    [SkippableFact]
    public async Task An_encoder_stopped_while_it_waits_for_the_sound_never_starts()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var router = new SignalRouter(new SilentSource(), new SignalRouterOptions(FirstSoundGraceMs: 60_000));
        using var output = router.Subscribe(EncoderSignalSource.Processed, "web");
        var sink = new RecordingSink();
        var enc = new StreamEncoder(Profile(), Ffmpeg!, output, () => sink);
        enc.Start();
        enc.Status.State.Should().Be(EncoderState.Connecting);
        enc.Status.LastError.Should().BeNull("attendre le son n'est pas une panne");

        var stop = Stopwatch.StartNew();
        await enc.DisposeAsync();
        stop.ElapsedMilliseconds.Should().BeLessThan(1000);
        enc.Status.State.Should().Be(EncoderState.Stopped);
        enc.PcmBytesFed.Should().Be(0);
        sink.Connected.Should().BeFalse();
    }

    [SkippableFact]
    public async Task The_connection_waits_for_the_first_bytes_of_ffmpeg_within_a_bound()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        // Source vivante qui ne rend rien : FFmpeg reste muet, la connexion part quand meme au bout du delai (le chien de garde des octets prend la suite).
        var sink = new RecordingSink();
        await using var enc = new StreamEncoder(Profile(), Ffmpeg!, new StarvedSource(), () => sink, new StreamEncoderOptions(StallTimeout: TimeSpan.Zero, FirstBytesTimeout: TimeSpan.FromMilliseconds(500)));
        var sw = Stopwatch.StartNew();
        enc.Start();
        await Task.Delay(300);
        sink.Connected.Should().BeFalse("aucun octet à envoyer");
        (await WaitAsync(() => sink.Connected, 5)).Should().BeTrue();
        sw.ElapsedMilliseconds.Should().BeGreaterThanOrEqualTo(480);
    }

    private sealed class StarvedSource : IPcmSource
    {
        public AudioFormat Format { get; } = new(Sr, 2);
        public bool IsLive => true;
        public int Read(Span<float> destination) => 0;
    }

    [SkippableFact]
    public async Task The_source_connects_when_the_delayed_sound_arrives_and_its_stream_starts_on_that_sound()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        const double delaySeconds = 1.5;
        var source = new ClockedTestSource();
        using var router = new SignalRouter(source);
        router.OutputDelayFrames = (long)(delaySeconds * Sr);
        long started = Stopwatch.GetTimestamp();
        router.Start();
        using var output = router.Subscribe(EncoderSignalSource.Processed, "web");
        var sink = new RecordingSink();
        await using var enc = new StreamEncoder(Profile(), Ffmpeg!, output, () => sink, new StreamEncoderOptions(StallTimeout: TimeSpan.Zero));

        var call = Stopwatch.StartNew();
        enc.Start();
        call.Stop();
        call.ElapsedMilliseconds.Should().BeLessThan(500, "l'hôte attend cet appel : il n'attend pas le son");
        await Task.Delay(300);
        sink.Connected.Should().BeFalse("le montage reste au flux de secours tant qu'il n'y a pas de son");
        enc.Status.State.Should().Be(EncoderState.Connecting);

        (await WaitAsync(() => sink.Connected, 10)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError}");
        ((sink.ConnectedTicks - started) / (double)Stopwatch.Frequency).Should().BeGreaterThanOrEqualTo(delaySeconds - 0.05, "pas de connexion avant la fin du retard");
        (await WaitAsync(() => sink.Length > 16_000, 10)).Should().BeTrue("le son part");

        var left = await DecodeAsync(sink.Bytes());
        left.Length.Should().BeGreaterThan(Sr / 2);
        LeadingSilenceSeconds(left).Should().BeLessThan(0.1, "seul le délai propre du codec MP3 précède le son");
    }
}
