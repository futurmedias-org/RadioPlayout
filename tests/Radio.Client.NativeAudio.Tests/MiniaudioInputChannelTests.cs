using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Mixing;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Client.NativeAudio.Tests;

/// <summary>
/// Canal d'entree choisi (micro a l'antenne et voice tracking : AVIO 2 canaux, entrees multicanales d'une matrice ou d'une carte Dante) sur le
/// backend null de miniaudio : le flux s'ouvre avec les canaux du peripherique, la selection est livree au format demande sans allocation sur
/// le thread de capture, une selection au-dela du peripherique est refusee a l'ouverture. Aucun vrai peripherique n'est ouvert.
/// </summary>
public class MiniaudioInputChannelTests
{
    [SkippableTheory]
    [InlineData(0, 1)] // Canal 1
    [InlineData(1, 1)] // Canal 2
    [InlineData(0, 2)] // paire 1-2
    public void A_channel_or_a_pair_of_the_input_is_delivered_in_the_requested_stereo(int offset, int count)
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        var probe = new CaptureProbe();
        using var input = (MiniaudioInput)backend.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, AudioFormat.Studio48, 10, offset, count), probe);
        input.Format.Should().Be(AudioFormat.Studio48);
        input.StreamChannels.Should().Be(2, "le peripherique null n'annonce pas ses canaux : sa stereo de mixage");
        input.ChannelLabel.Should().Be(InputChannelMap.Label(offset, count));

        input.Start();
        const int warmup = 10, last = 40;
        Native.WaitUntil(() => probe.Count > last, TimeSpan.FromSeconds(10)).Should().BeTrue();
        input.Stop();
        probe.Samples.Take(last).Should().OnlyContain(s => s == 480 * 2, "blocs stereo au format demande");
        (probe.Allocated[last] - probe.Allocated[warmup]).Should().Be(0, "l'extraction du canal n'alloue pas sur le thread de capture");
    }

    [SkippableFact]
    public void A_channel_beyond_the_input_is_refused_when_opening()
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        var probe = new CaptureProbe();
        var act = () => backend.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, AudioFormat.Studio48, 10, ChannelOffset: 4, ChannelCount: 1), probe);
        act.Should().Throw<InvalidOperationException>().WithMessage("*le canal 5*");
        var pair = () => backend.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, AudioFormat.Studio48, 10, ChannelOffset: 2, ChannelCount: 2), probe);
        pair.Should().Throw<InvalidOperationException>().WithMessage("*les canaux 3-4*");
        probe.Count.Should().Be(0);
    }

    [SkippableFact]
    public void A_live_input_on_the_bus_follows_the_null_capture_without_allocating()
    {
        Native.Require();
        using var backend = new MiniaudioInputBackend(nullBackend: true);
        using var engine = new AudioEngine(AudioFormat.Studio48, new NullAudioBackend(), new ConstantDecoderFactory(), new AudioEngineOptions(MaxBufferFrames: 4096));
        var air = engine.CreateBus("AIR");
        var source = new LiveInputSource("MICRO", air.Format, air.MaxBufferFrames, processing: new VoiceProcessor());
        air.AddLiveInput(source);
        var probe = new CaptureProbe();
        using var input = backend.OpenInput(new AudioInputSettings(AudioApi.WasapiShared, null, AudioFormat.Studio48, 10, ChannelOffset: 1, ChannelCount: 1), new Forward(source, probe));
        input.Start();
        source.Open();
        var mix = new float[480 * 2];
        // Le bus est rendu a la main au rythme de la capture du backend null (horloge differente : la derive reelle de deux horloges).
        var sw = System.Diagnostics.Stopwatch.StartNew();
        long rendered = 0;
        while (sw.ElapsedMilliseconds < 1500)
        {
            long due = sw.ElapsedTicks * 48000 / System.Diagnostics.Stopwatch.Frequency;
            while (rendered + 480 <= due) { air.Render(mix, 480); rendered += 480; }
            Thread.Sleep(2);
        }
        input.Stop();
        source.IsStreaming.Should().BeTrue("le rendu lit la capture du backend null");
        source.CapturedFrames.Should().BeGreaterThan(48000);
        mix.Should().OnlyContain(v => v == 0f, "le backend null livre du silence : rien n'est invente");
        air.Stats.LiveInputFaults.Should().Be(0);
        (probe.Allocated[Math.Min(probe.Count, CaptureProbe.Capacity) - 1] - probe.Allocated[10]).Should().Be(0, "capture, traitement de la voix et depot dans l'anneau sans allocation");
    }

    /// <summary>Capture vers l'entree en direct, mesuree par la sonde (allocations du thread de capture).</summary>
    private sealed class Forward : IAudioCaptureCallback
    {
        private readonly IAudioCaptureCallback _target;
        private readonly CaptureProbe _probe;
        public Forward(IAudioCaptureCallback target, CaptureProbe probe) { _target = target; _probe = probe; }
        public void Capture(ReadOnlySpan<float> interleaved, int frames)
        {
            _target.Capture(interleaved, frames);
            _probe.Capture(interleaved, frames);
        }
    }
}
