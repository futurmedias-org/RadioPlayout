using System.Runtime.Versioning;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Client.NativeAudio.Tests;

/// <summary>
/// Essais sur le vrai pilote du systeme, seulement avec RADIO_NATIVE_AUDIO_HARDWARE=1 : enumeration des sorties et des entrees, et
/// ouverture de la sortie par defaut EN PARTAGE, en ne rendant que du silence, le temps de compter les callbacks. Jamais de son audible,
/// jamais de mode exclusif, jamais de capture.
/// </summary>
public class HardwareTests
{
    private readonly ITestOutputHelper _out;

    public HardwareTests(ITestOutputHelper output) => _out = output;

    [SkippableFact]
    public void System_driver_enumerates_outputs_and_inputs_with_their_mix_format()
    {
        Native.RequireHardware();
        using var context = new MiniaudioContext();
        context.Backend.Should().BeOneOf(NativeAudioBackend.Wasapi, NativeAudioBackend.CoreAudio, NativeAudioBackend.PulseAudio, NativeAudioBackend.Alsa);
        _out.WriteLine($"Pilote : {context.BackendName} ({context.Backend}), miniaudio {MiniaudioLibrary.MiniaudioVersion}");
        foreach (var d in context.Devices(capture: false, withFormat: true))
            _out.WriteLine($"  sortie {(d.IsDefault ? "*" : " ")} {d.Name} · {d.Channels} canaux, {d.SampleRate} Hz · {d.Id}");
        foreach (var d in context.Devices(capture: true, withFormat: true))
            _out.WriteLine($"  entrée {(d.IsDefault ? "*" : " ")} {d.Name} · {d.Channels} canaux, {d.SampleRate} Hz · {d.Id}");

        var outputs = context.Devices(capture: false, withFormat: true);
        outputs.Where(d => d.IsDefault).Should().HaveCountLessThanOrEqualTo(1);
        if (outputs.Count > 0)
        {
            var (channels, rate) = context.MixFormat(capture: false, null);
            _out.WriteLine($"Format de mixage de la sortie par défaut : {channels} canaux, {rate} Hz");
            rate.Should().BeGreaterThan(0);
            channels.Should().BeGreaterThan(0);
            outputs.Should().OnlyContain(d => d.Id.Length > 0 && d.Name.Length > 0);
        }
    }

    [SkippableFact]
    public void Wasapi_ids_are_the_endpoint_ids_naudio_gives()
    {
        Native.RequireHardware();
        Skip.IfNot(OperatingSystem.IsWindows(), "WASAPI : Windows seulement");
        using var context = new MiniaudioContext();
        var (naudioOutputs, naudioInputs) = NAudioEndpointIds();
        var outputs = context.Devices(capture: false).Select(d => d.Id).ToList();
        var inputs = context.Devices(capture: true).Select(d => d.Id).ToList();
        _out.WriteLine($"Sorties : miniaudio {outputs.Count}, NAudio {naudioOutputs.Count} ; entrées : miniaudio {inputs.Count}, NAudio {naudioInputs.Count}");
        foreach (var id in outputs) _out.WriteLine("  " + id);
        outputs.Should().BeEquivalentTo(naudioOutputs, "un DeviceId enregistre par le poste NAudio doit designer le meme peripherique");
        inputs.Should().BeEquivalentTo(naudioInputs);
        var defaultId = context.Devices(capture: false).FirstOrDefault(d => d.IsDefault)?.Id;
        defaultId.Should().Be(NAudioDefaultRenderId());
    }

    [SupportedOSPlatform("windows")]
    private static (List<string> Outputs, List<string> Inputs) NAudioEndpointIds()
    {
        using var enumerator = new NAudio.CoreAudioApi.MMDeviceEnumerator();
        var outputs = enumerator.EnumerateAudioEndPoints(NAudio.CoreAudioApi.DataFlow.Render, NAudio.CoreAudioApi.DeviceState.Active).Select(d => d.ID).ToList();
        var inputs = enumerator.EnumerateAudioEndPoints(NAudio.CoreAudioApi.DataFlow.Capture, NAudio.CoreAudioApi.DeviceState.Active).Select(d => d.ID).ToList();
        return (outputs, inputs);
    }

    [SupportedOSPlatform("windows")]
    private static string? NAudioDefaultRenderId()
    {
        using var enumerator = new NAudio.CoreAudioApi.MMDeviceEnumerator();
        try { return enumerator.GetDefaultAudioEndpoint(NAudio.CoreAudioApi.DataFlow.Render, NAudio.CoreAudioApi.Role.Multimedia).ID; }
        catch (Exception) { return null; }
    }

    [SkippableFact]
    public void Default_output_opens_shared_and_is_called_back_while_rendering_silence()
    {
        Native.RequireHardware();
        using var backend = new MiniaudioBackend();
        Skip.If(backend.EnumerateOutputDevices().Count == 0, "aucune sortie sur ce poste");
        var mix = backend.GetSharedMixFormat(null);
        var format = new AudioFormat(mix.SampleRate, 2);
        var probe = new RenderProbe(); // rend du silence : interleaved.Clear()
        var api = backend.Context.SharedApi;
        using var output = (MiniaudioOutput)backend.OpenOutput(new AudioOutputSettings(api, null, format, 20), probe);
        output.EffectiveApi.Should().Be(api, "toujours en partage");
        output.Start();
        Thread.Sleep(1500);
        output.Stop();
        _out.WriteLine($"{output.DeviceName} : moteur {format.SampleRate} Hz / {format.Channels} canaux, périphérique {output.DeviceFormat.SampleRate} Hz / {output.DeviceFormat.Channels} canaux, " +
                       $"blocs de {output.BufferFrames} frames (période du pilote {output.DevicePeriodFrames}), {probe.Count} callbacks en 1,5 s, {output.EffectiveApi}");
        output.DeviceFormat.SampleRate.Should().Be(format.SampleRate, "le moteur tourne a la frequence de mixage du peripherique : aucun reechantillonnage");
        probe.Count.Should().BeInRange(40, 110, "20 ms par bloc : environ 75 callbacks en 1,5 s");
        output.ObservedCallbackFrames.Should().Be(output.BufferFrames);
        int n = Math.Min(probe.Count, RenderProbe.Capacity);
        probe.Samples.Take(n).Should().OnlyContain(s => s == output.BufferFrames * 2);
        probe.Threads.Skip(10).Take(n - 10).Should().OnlyContain(t => t == probe.Threads[10], "un seul thread de pilote");
        (probe.Allocated[n - 1] - probe.Allocated[10]).Should().Be(0, "le thread du pilote n'alloue pas");
    }
}
