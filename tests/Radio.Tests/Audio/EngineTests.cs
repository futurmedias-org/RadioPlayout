using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Xunit;

namespace Radio.Tests.Audio;

public class EngineTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    [Fact]
    public void Null_backend_clocks_the_bus_at_the_requested_rate()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory());
        var bus = engine.CreateBus("clock");
        var output = engine.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        output.BufferFrames.Should().Be(480);

        Thread.Sleep(500);
        var s = bus.Stats.Snapshot();
        // 500 ms a 10 ms par bloc : ~50 callbacks. Tolerance large : machine de CI.
        s.Callbacks.Should().BeInRange(35, 65);
        s.Overruns.Should().Be(0);
        s.MaxRenderMs.Should().BeLessThan(10);
    }

    [Fact]
    public void Output_started_event_is_published_on_the_channel()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory());
        var bus = engine.CreateBus("b");
        engine.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 20));
        var sw = Stopwatch.StartNew();
        AudioEvent? found = null;
        while (sw.ElapsedMilliseconds < 1000 && found is null)
            if (engine.Events.TryRead(out var e) && e.Kind == AudioEventKind.OutputStarted) found = e;
        found.Should().NotBeNull();
        found!.Value.Data.Should().Be(960);
    }

    [Fact]
    public void Playing_through_the_null_output_is_gapless_and_underrun_free()
    {
        long silentBlocksWhilePlaying = 0;
        long blocks = 0;
        var backend = new NullAudioBackend();
        backend.Tap = (buf, frames) =>
        {
            blocks++;
            if (blocks > 5 && blocks < 40 && buf[0] == 0f) silentBlocksWhilePlaying++;
        };
        using var engine = new AudioEngine(Fmt, backend, new SyntheticDecoderFactory());
        var bus = engine.CreateBus("b");
        var a = engine.CreatePlayer(bus);
        var b = engine.CreatePlayer(bus);
        a.Load(new PlayerItem("const:0.5:24000", TimeSpan.Zero, null, Fmt.DurationFromFrames(24000), TimeSpan.Zero));
        b.Load(new PlayerItem("const:0.5:24000", TimeSpan.Zero, null, null, TimeSpan.Zero));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.ArmNext(b);
        a.Play();
        engine.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));

        Thread.Sleep(1200); // 24000 + 24000 frames = 1 s d'audio
        silentBlocksWhilePlaying.Should().Be(0);
        a.Underruns.Should().Be(0);
        b.Underruns.Should().Be(0);
        bus.Stats.Snapshot().Overruns.Should().Be(0);
    }

    [Fact]
    public void Ffmpeg_decoder_roundtrips_a_wav_file()
    {
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        if (ffmpeg is null) return; // pas de ffmpeg sur la machine : test ignore silencieusement

        string path = Path.Combine(Path.GetTempPath(), $"radio-test-{Guid.NewGuid():N}.wav");
        try
        {
            WriteWav(path, 48000, 4800, 0.25f);
            var factory = new FfmpegDecoderFactory(ffmpeg);
            using var dec = factory.Open(path, Fmt);
            dec.Seek(TimeSpan.Zero);
            var buf = new float[48000 * 2];
            int total = 0, got;
            while ((got = dec.Read(buf.AsSpan(total * 2), 1024)) > 0) total += got;
            total.Should().Be(4800);
            buf[100 * 2].Should().BeApproximately(0.25f, 1e-4f);
            buf[4799 * 2 + 1].Should().BeApproximately(0.25f, 1e-4f);
        }
        finally { File.Delete(path); }
    }

    [Fact]
    public void Ffmpeg_decoder_resamples_and_seeks()
    {
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        if (ffmpeg is null) return;

        string path = Path.Combine(Path.GetTempPath(), $"radio-test-{Guid.NewGuid():N}.wav");
        try
        {
            WriteWav(path, 44100, 44100, 0.5f); // 1 s a 44.1 kHz
            var factory = new FfmpegDecoderFactory(ffmpeg);
            using var dec = factory.Open(path, Fmt);
            dec.Seek(TimeSpan.FromMilliseconds(500));
            var buf = new float[48000 * 2];
            int total = 0, got;
            while ((got = dec.Read(buf.AsSpan(total * 2), 2048)) > 0) total += got;
            total.Should().BeInRange(23900, 24100, "0,5 s restante a 48 kHz");
            buf[1000 * 2].Should().BeApproximately(0.5f, 1e-3f);
        }
        finally { File.Delete(path); }
    }

    [Fact]
    public void Ffmpeg_decoder_reports_missing_file()
    {
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        if (ffmpeg is null) return;
        var act = () => new FfmpegDecoderFactory(ffmpeg).Open(@"Z:\nexiste\pas.mp3", Fmt);
        act.Should().Throw<FileNotFoundException>();
    }

    private static void WriteWav(string path, int rate, int frames, float value)
    {
        using var w = new BinaryWriter(File.Create(path));
        int dataBytes = frames * 4;
        w.Write("RIFF"u8); w.Write(36 + dataBytes); w.Write("WAVE"u8);
        w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)2); w.Write(rate); w.Write(rate * 4); w.Write((short)4); w.Write((short)16);
        w.Write("data"u8); w.Write(dataBytes);
        short s = (short)(value * 32767);
        for (int i = 0; i < frames; i++) { w.Write(s); w.Write(s); }
    }
}
