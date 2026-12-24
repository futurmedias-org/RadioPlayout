using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Tests.Audio.Recording;

/// <summary>Entree logicielle : cadence, generateur, silence par defaut, robustesse du callback.</summary>
public sealed class NullAudioInputBackendTests
{
    private sealed class Counter : IAudioCaptureCallback
    {
        public long Frames;
        public long Blocks;
        public double Sum;
        public bool Throw;

        public void Capture(ReadOnlySpan<float> interleaved, int frames)
        {
            Interlocked.Add(ref Frames, frames);
            Interlocked.Increment(ref Blocks);
            double s = 0;
            foreach (var v in interleaved) s += Math.Abs(v);
            Sum += s;
            if (Throw) throw new InvalidOperationException("callback en panne (test)");
        }
    }

    [Fact]
    public void Software_input_is_clocked_at_the_requested_rate()
    {
        var backend = new NullAudioInputBackend();
        backend.EnumerateInputDevices().Should().ContainSingle(d => d.Api == AudioApi.Null && d.IsDefault);
        var counter = new Counter();
        var fmt = new AudioFormat(48000, 2);
        using var input = backend.OpenInput(AudioInputSettings.Null(fmt, latencyMs: 10), counter);
        input.Format.Should().Be(fmt);
        input.BufferFrames.Should().Be(480);
        input.IsRunning.Should().BeFalse();

        var sw = Stopwatch.StartNew();
        input.Start();
        input.IsRunning.Should().BeTrue();
        Thread.Sleep(500);
        input.Stop();
        sw.Stop();
        input.IsRunning.Should().BeFalse();

        double expected = sw.Elapsed.TotalSeconds * fmt.SampleRate;
        // Tolerance large : machine de CI, ordonnanceur Windows, mais l'ordre de grandeur doit etre tenu.
        Volatile.Read(ref counter.Frames).Should().BeInRange((long)(expected * 0.7), (long)(expected * 1.3));
        counter.Sum.Should().Be(0, "sans generateur, l'entree livre du silence");
    }

    [Fact]
    public void Generator_feeds_the_callback_and_the_rest_of_the_block_is_zeroed()
    {
        int calls = 0;
        var backend = new NullAudioInputBackend((span, frames) =>
        {
            calls++;
            span.Fill(0.5f);
            return frames / 2; // seule la premiere moitie compte : le backend efface le reste
        });
        var received = new List<float[]>();
        var probe = new Probe(received);
        using var input = backend.OpenInput(AudioInputSettings.Null(new AudioFormat(8000, 1), 50), probe);
        input.Start();
        Thread.Sleep(200);
        input.Stop();
        calls.Should().BeGreaterThan(1);
        received.Should().NotBeEmpty();
        var block = received[0];
        block.Length.Should().Be(400);
        block.Take(200).Should().OnlyContain(v => v == 0.5f);
        block.Skip(200).Should().OnlyContain(v => v == 0f);
    }

    [Fact]
    public void A_throwing_callback_does_not_stop_the_stream()
    {
        var counter = new Counter { Throw = true };
        using var input = new NullAudioInputBackend().OpenInput(AudioInputSettings.Null(new AudioFormat(48000, 2), 10), counter);
        input.Start();
        Thread.Sleep(100);
        input.Stop();
        Volatile.Read(ref counter.Blocks).Should().BeGreaterThan(3);
    }

    private sealed class Probe : IAudioCaptureCallback
    {
        private readonly List<float[]> _blocks;
        public Probe(List<float[]> blocks) => _blocks = blocks;
        public void Capture(ReadOnlySpan<float> interleaved, int frames)
        {
            lock (_blocks) _blocks.Add(interleaved.ToArray());
        }
    }
}
