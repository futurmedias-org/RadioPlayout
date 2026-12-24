using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Client.NativeAudio.Tests;

/// <summary>Entrees miniaudio sur le backend null : blocs livres au format demande, cycle de vie, contrat temps reel du thread de capture.</summary>
public class MiniaudioInputTests
{
    [SkippableFact]
    public void Null_backend_enumerates_one_default_input_with_its_format()
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        var inputs = backend.EnumerateInputDevices();
        inputs.Should().ContainSingle();
        inputs[0].Id.Should().Be("null");
        inputs[0].IsDefault.Should().BeTrue();
        inputs[0].Channels.Should().Be(2, "le backend null n'impose rien : valeurs indicatives");
        inputs[0].SampleRate.Should().Be(48000);
    }

    [SkippableTheory]
    [InlineData(48000, 2, 20, 960)]
    [InlineData(44100, 1, 10, 441)]
    public void Null_input_delivers_blocks_in_the_requested_format(int rate, int channels, int latencyMs, int expectedFrames)
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        var probe = new CaptureProbe();
        var format = new AudioFormat(rate, channels);
        using var input = (MiniaudioInput)backend.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, format, latencyMs), probe);
        input.Format.Should().Be(format);
        input.BufferFrames.Should().Be(expectedFrames);
        input.DeviceName.Should().Be("NULL Capture Device");
        input.IsRunning.Should().BeFalse();

        input.Start();
        input.IsRunning.Should().BeTrue();
        Native.WaitUntil(() => probe.Count >= 5, TimeSpan.FromSeconds(5)).Should().BeTrue("le backend null livre des blocs a la cadence demandee");
        input.Stop();
        input.IsRunning.Should().BeFalse();
        int stopped = probe.Count;
        Thread.Sleep(60);
        probe.Count.Should().Be(stopped, "une entree arretee ne livre plus rien");

        int n = Math.Min(probe.Count, CaptureProbe.Capacity);
        probe.Frames.Take(n).Should().OnlyContain(f => f == expectedFrames);
        probe.Samples.Take(n).Should().OnlyContain(s => s == expectedFrames * channels, "float32 entrelace au nombre de canaux demande");
        probe.Peak.Should().Be(0f, "le backend null livre du silence");
        input.Blocks.Should().Be(probe.Count);
    }

    [SkippableFact]
    public void Input_starts_stops_and_closes_repeatedly_and_survives_a_failing_callback()
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        var probe = new CaptureProbe { Throw = true };
        var input = (MiniaudioInput)backend.OpenInput(AudioInputSettings.Null(AudioFormat.Studio48, 10), probe);
        for (int round = 0; round < 3; round++)
        {
            int before = probe.Count;
            input.Start();
            Native.WaitUntil(() => probe.Count >= before + 3, TimeSpan.FromSeconds(5)).Should().BeTrue($"tour {round}");
            input.Stop();
        }
        input.CallbackFaults.Should().BeGreaterThanOrEqualTo(9, "chaque panne du callback est comptee, le flux continue");
        input.Dispose();
        input.Dispose();

        for (int i = 0; i < 10; i++)
        {
            using var again = backend.OpenInput(AudioInputSettings.Null(AudioFormat.Studio48, 10), new CaptureProbe());
            if (i % 2 == 1) again.Start();
        }
    }

    [SkippableFact]
    public void Capture_thread_allocates_zero_bytes()
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        var probe = new CaptureProbe();
        using var input = backend.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, AudioFormat.Studio48, 10), probe);
        input.Start();
        const int warmup = 10, last = 60;
        Native.WaitUntil(() => probe.Count > last, TimeSpan.FromSeconds(10)).Should().BeTrue();
        input.Stop();
        probe.Threads.Skip(warmup).Take(last - warmup + 1).Should().OnlyContain(t => t == probe.Threads[warmup]);
        (probe.Allocated[last] - probe.Allocated[warmup]).Should().Be(0, "le thread de capture ne doit jamais allouer");
    }

    [SkippableFact]
    public void Asio_unknown_devices_and_bad_formats_are_refused_at_open()
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        var probe = new CaptureProbe();
        backend.Invoking(b => b.OpenInput(new AudioInputSettings(AudioApi.Asio, null, AudioFormat.Studio48, 10), probe)).Should().Throw<NotSupportedException>();
        backend.Invoking(b => b.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, "micro-inexistant", AudioFormat.Studio48, 10), probe)).Should().Throw<ArgumentException>();
        backend.Invoking(b => b.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, new AudioFormat(48000, 0), 10), probe)).Should().Throw<ArgumentException>();
        probe.Count.Should().Be(0);
    }

    [SkippableFact]
    public void Output_and_input_share_one_context()
    {
        Native.Require();
        using var context = new MiniaudioContext(nullBackend: true);
        var outputs = new MiniaudioBackend(context);
        var inputs = new MiniaudioInputBackend(context);
        var render = new RenderProbe();
        var capture = new CaptureProbe();
        var output = outputs.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, AudioFormat.Studio48, 10), render);
        var input = inputs.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, AudioFormat.Studio48, 10), capture);
        output.Start();
        input.Start();
        Native.WaitUntil(() => render.Count >= 3 && capture.Count >= 3, TimeSpan.FromSeconds(5)).Should().BeTrue();
        // Fermer le contexte ferme ce qui reste ouvert : plus aucun callback ensuite.
        context.Dispose();
        int r = render.Count, c = capture.Count;
        Thread.Sleep(60);
        render.Count.Should().Be(r);
        capture.Count.Should().Be(c);
        output.Dispose();
        input.Dispose();
    }
}
