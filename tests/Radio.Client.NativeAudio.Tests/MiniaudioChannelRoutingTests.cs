using FluentAssertions;
using Radio.Audio;
using Xunit;

namespace Radio.Client.NativeAudio.Tests;

/// <summary>
/// Canaux choisis sur un peripherique multicanal (matrice virtuelle, Dante, VBAN) : la stereo du moteur deposee a ChannelOffset, les
/// autres canaux muets, et une paire au-dela du peripherique refusee a l'ouverture avec une phrase claire.
/// </summary>
public class MiniaudioChannelRoutingTests
{
    [Fact]
    public void Stereo_lands_on_the_chosen_pair_and_the_other_channels_stay_silent()
    {
        float[] engine = { 0.1f, 0.2f, 0.3f, 0.4f, 0.5f, 0.6f }; // 3 frames stereo
        var device = new float[3 * 8];
        Array.Fill(device, 9f); // ce qui restait du bloc precedent
        MiniaudioOutput.Route(engine, device, frames: 3, source: 2, channels: 8, offset: 2);
        for (int f = 0; f < 3; f++)
        {
            var frame = device.AsSpan(f * 8, 8).ToArray();
            frame.Should().Equal(0f, 0f, engine[f * 2], engine[f * 2 + 1], 0f, 0f, 0f, 0f);
        }
    }

    [Fact]
    public void The_last_pair_of_the_device_is_reachable()
    {
        float[] engine = { 1f, -1f };
        var device = new float[64];
        MiniaudioOutput.Route(engine, device, frames: 1, source: 2, channels: 64, offset: 62);
        device[62].Should().Be(1f);
        device[63].Should().Be(-1f);
        device.Take(62).Should().OnlyContain(v => v == 0f);
    }

    [SkippableFact]
    public void A_pair_beyond_the_device_is_refused_when_opening()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var act = () => backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, new AudioFormat(48000, 2), 20, ChannelOffset: 2), new RenderProbe());
        // Le peripherique null n'annonce pas ses canaux (0) ; une carte reelle a 2 canaux dirait « n'a que 2 canaux ».
        act.Should().Throw<InvalidOperationException>().WithMessage("*canaux 3-4*");
    }

    [SkippableFact]
    public void Channels_one_and_two_open_as_before()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        using var output = (MiniaudioOutput)backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, new AudioFormat(48000, 2), 20, ChannelOffset: 0), new RenderProbe());
        output.ChannelOffset.Should().Be(0);
        output.Format.Should().Be(new AudioFormat(48000, 2));
    }
}
