using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Xunit;

namespace Radio.Client.NativeAudio.Tests;

/// <summary>
/// Sorties miniaudio sur le backend null (horloge logicielle de miniaudio, aucune carte son) : format negocie, cycle de vie, repli de
/// l'exclusif, et contrat temps reel du thread du pilote (aucune allocation, meme methode que RtContractTests).
/// </summary>
public class MiniaudioOutputTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    [SkippableFact]
    public void Library_reports_the_pinned_miniaudio_version()
    {
        Native.Require();
        MiniaudioLibrary.MiniaudioVersion.Should().Be("0.11.26");
        using var context = new MiniaudioContext(nullBackend: true);
        context.Backend.Should().Be(NativeAudioBackend.Null);
        context.IsSystemDriver.Should().BeFalse();
    }

    [SkippableFact]
    public void Null_backend_enumerates_one_default_output()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var outputs = backend.EnumerateOutputDevices();
        outputs.Should().ContainSingle();
        outputs[0].Id.Should().Be("null");
        outputs[0].IsDefault.Should().BeTrue();
        backend.Context.ResolveId(capture: false, "null").Should().Be("null");
        backend.Context.ResolveId(capture: false, "playback").Should().Be("null", "une partie du nom suffit, comme avec NAudio");
        backend.Context.ResolveId(capture: false, null).Should().BeNull("peripherique par defaut");
        var act = () => backend.Context.ResolveId(capture: false, "carte-inexistante");
        act.Should().Throw<ArgumentException>().WithMessage("*introuvable*");
        backend.GetSharedMixFormat(null).Should().Be(new AudioFormat(MiniaudioBackend.DefaultSampleRate, 2), "le backend null n'impose rien : 48 kHz stereo");
    }

    [SkippableTheory]
    [InlineData(44100, 2, 20, 882)]
    [InlineData(48000, 2, 10, 480)]
    [InlineData(96000, 1, 5, 480)]
    [InlineData(48000, 2, 1, 144)]     // borne basse : 3 ms
    [InlineData(48000, 2, 900, 9600)]  // borne haute : 200 ms
    public void Output_negotiates_the_requested_format_and_period(int rate, int channels, int latencyMs, int expectedFrames)
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var format = new AudioFormat(rate, channels);
        using var output = backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, format, latencyMs), new RenderProbe());
        output.Format.Should().Be(format);
        output.BufferFrames.Should().Be(expectedFrames, "periode = latence demandee, bornee entre 3 et 200 ms, a la frequence du moteur");
        output.EffectiveApi.Should().Be(AudioApi.WasapiShared);
        output.DeviceName.Should().Be("NULL Playback Device");
        var native = (MiniaudioOutput)output;
        native.DeviceFormat.Should().Be(format, "le backend null prend le format tel quel");
        native.FallbackReason.Should().BeNull();
    }

    [SkippableFact]
    public void Output_starts_stops_and_closes_repeatedly()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var probe = new RenderProbe();
        var output = (MiniaudioOutput)backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, Fmt, 10), probe);
        output.Stop(); // arreter une sortie jamais demarree : sans effet
        for (int round = 0; round < 4; round++)
        {
            int before = probe.Count;
            output.Start();
            output.Start(); // deux fois : sans effet
            Native.WaitUntil(() => probe.Count >= before + 3, TimeSpan.FromSeconds(5)).Should().BeTrue($"le pilote rappelle le rendu (tour {round})");
            output.Stop();
            int stopped = probe.Count;
            Thread.Sleep(60);
            probe.Count.Should().Be(stopped, "une sortie arretee ne rend plus rien");
        }
        output.ObservedCallbackFrames.Should().Be(output.BufferFrames, "blocs de taille fixe");
        output.Callbacks.Should().Be(probe.Count);
        output.Dispose();
        output.Dispose(); // deux fois : sans effet

        for (int i = 0; i < 10; i++)
        {
            using var again = backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, Fmt, 10), new RenderProbe());
            if (i % 2 == 0) again.Start();
        }
    }

    [SkippableFact]
    public void Every_callback_receives_the_whole_buffer_in_fixed_blocks()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var probe = new RenderProbe();
        using var output = backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, new AudioFormat(44100, 2), 20), probe);
        output.Start();
        Native.WaitUntil(() => probe.Count >= 10, TimeSpan.FromSeconds(5)).Should().BeTrue();
        output.Stop();
        int n = Math.Min(probe.Count, RenderProbe.Capacity);
        probe.Frames.Take(n).Should().OnlyContain(f => f == 882);
        probe.Samples.Take(n).Should().OnlyContain(s => s == 882 * 2, "frames x canaux : tout le tampon");
    }

    [SkippableFact]
    public void A_failing_render_is_counted_and_the_output_keeps_running()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var probe = new RenderProbe { Throw = true };
        var output = (MiniaudioOutput)backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, Fmt, 10), probe);
        output.Start();
        Native.WaitUntil(() => probe.Count >= 5, TimeSpan.FromSeconds(5)).Should().BeTrue("le pilote continue de rappeler malgre les pannes");
        output.Stop();
        output.CallbackFaults.Should().BeGreaterThanOrEqualTo(5);
        output.Dispose();
    }

    [SkippableFact]
    public void Exclusive_refused_falls_back_to_shared_and_says_so()
    {
        Native.Require();
        using var context = MiniaudioContext.NullRefusingExclusive();
        var backend = new MiniaudioBackend(context);
        using (var output = backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiExclusive, null, Fmt, 10), new RenderProbe()))
        {
            output.EffectiveApi.Should().Be(AudioApi.WasapiShared, "l'exclusif refuse se replie en partage sur le meme peripherique");
            ((MiniaudioOutput)output).FallbackReason.Should().NotBeNullOrEmpty();
        }

        using var plain = new MiniaudioBackend(nullBackend: true);
        using var granted = plain.OpenOutput(new AudioOutputSettings(AudioApi.WasapiExclusive, null, Fmt, 10), new RenderProbe());
        granted.EffectiveApi.Should().Be(AudioApi.WasapiExclusive, "accorde, l'exclusif est dit tel quel");
        ((MiniaudioOutput)granted).FallbackReason.Should().BeNull();
    }

    [SkippableFact]
    public void Asio_unknown_devices_and_bad_formats_are_refused_at_open()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var probe = new RenderProbe();
        backend.Invoking(b => b.OpenOutput(new AudioOutputSettings(AudioApi.Asio, "asio:Pilote", Fmt, 10), probe)).Should().Throw<NotSupportedException>();
        backend.Invoking(b => b.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, "carte-inexistante", Fmt, 10), probe)).Should().Throw<ArgumentException>();
        backend.Invoking(b => b.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, new AudioFormat(0, 2), 10), probe)).Should().Throw<ArgumentException>();
        probe.Count.Should().Be(0);
    }

    [SkippableFact]
    public void Engine_bus_opens_on_miniaudio_and_is_rendered_by_the_driver_thread()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        using var engine = new AudioEngine(Fmt, backend, new ConstantDecoderFactory());
        var bus = engine.CreateBus("PFL");
        var output = engine.OpenOutput(bus, new AudioOutputSettings(AudioApi.WasapiShared, null, Fmt, 10));
        output.EffectiveApi.Should().Be(AudioApi.WasapiShared);
        var player = engine.CreatePlayer(bus);
        player.Load(new PlayerItem("const:0.25:480000", TimeSpan.Zero, null, null, TimeSpan.Zero));
        player.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        player.Play();
        Native.WaitUntil(() => bus.Stats.Callbacks >= 10 && bus.PeakLeft > 0.2f, TimeSpan.FromSeconds(5)).Should().BeTrue("le bus est rendu par le thread de miniaudio");
        bus.PeakLeft.Should().BeApproximately(0.25f, 1e-4f);
        engine.CloseOutput(output);
    }

    [SkippableFact]
    public void Driver_thread_allocates_zero_bytes_while_rendering_a_playing_bus()
    {
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        using var engine = new AudioEngine(Fmt, backend, new ConstantDecoderFactory());
        var bus = engine.CreateBus("AIR");
        var player = engine.CreatePlayer(bus);
        player.Load(new PlayerItem("const:0.5:960000", TimeSpan.Zero, null, null, TimeSpan.Zero));
        player.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        player.Play();

        // Le bus est rendu a travers une sonde : thread du pilote -> callback natif -> sonde -> bus -> player.
        var probe = new RenderProbe(bus);
        using var output = backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, Fmt, 10), probe);
        output.Start();
        const int warmup = 10, last = 80;
        Native.WaitUntil(() => probe.Count > last, TimeSpan.FromSeconds(10)).Should().BeTrue();
        output.Stop();

        probe.Threads.Skip(warmup).Take(last - warmup + 1).Should().OnlyContain(t => t == probe.Threads[warmup], "un seul thread de pilote");
        (probe.Allocated[last] - probe.Allocated[warmup]).Should().Be(0, "le thread audio ne doit jamais allouer (callback natif, sonde et bus compris)");
        bus.PeakLeft.Should().BeApproximately(0.5f, 1e-4f, "le player a bien joue pendant la mesure");
    }

    [SkippableFact]
    public void Allocation_measure_sees_an_allocation_on_the_driver_thread()
    {
        // Temoin du test precedent : la meme mesure, avec un rendu qui alloue, ne doit pas rester a zero.
        Native.Require();
        using var backend = new MiniaudioBackend(nullBackend: true);
        var probe = new RenderProbe { Allocate = true };
        using var output = backend.OpenOutput(new AudioOutputSettings(AudioApi.WasapiShared, null, Fmt, 10), probe);
        output.Start();
        const int warmup = 5, last = 20;
        Native.WaitUntil(() => probe.Count > last, TimeSpan.FromSeconds(10)).Should().BeTrue();
        output.Stop();
        (probe.Allocated[last] - probe.Allocated[warmup]).Should().BeGreaterThanOrEqualTo((last - warmup) * 64L);
    }

    /// <summary>Le callback natif lui-meme, appele comme le ferait le pilote (sans bibliotheque native : il est entierement en C#).</summary>
    [Fact]
    public unsafe void Native_callback_always_fills_the_whole_buffer()
    {
        var render = (delegate* unmanaged[Cdecl]<void*, float*, uint, uint, void>)MiniaudioOutput.RenderPointer;
        var probe = new FillingCallback(0.75f);
        var output = new MiniaudioOutput(probe, Fmt);
        var handle = System.Runtime.InteropServices.GCHandle.Alloc(output);
        try
        {
            var buffer = new float[10_000 * 2];
            fixed (float* p = buffer)
            {
                void* user = (void*)System.Runtime.InteropServices.GCHandle.ToIntPtr(handle);

                // Sortie arretee : silence, le rendu n'est pas appele.
                Array.Fill(buffer, float.NaN);
                render(user, p, 10_000, 2);
                buffer.Should().OnlyContain(v => v == 0f);
                probe.Calls.Should().Be(0);

                // En marche : 10 000 frames rendues en blocs de 4096 au plus, tout le tampon ecrit.
                output.SetRunningForTests(true);
                Array.Fill(buffer, float.NaN);
                render(user, p, 10_000, 2);
                buffer.Should().OnlyContain(v => v == 0.75f);
                probe.Blocks.Should().Equal(4096, 4096, 1808);
                output.ObservedCallbackFrames.Should().Be(10_000);

                // Rendu en panne : silence sur le bloc fautif, aucune exception vers le pilote.
                probe.Throw = true;
                Array.Fill(buffer, float.NaN);
                render(user, p, 512, 2);
                buffer.Take(1024).Should().OnlyContain(v => v == 0f);
                output.CallbackFaults.Should().Be(1);
            }
        }
        finally
        {
            handle.Free();
        }
    }

    /// <summary>Rendu qui ecrit une valeur constante (ou leve) et note la taille des blocs.</summary>
    private sealed class FillingCallback : IAudioRenderCallback
    {
        private readonly float _value;
        public FillingCallback(float value) => _value = value;
        public bool Throw { get; set; }
        public List<int> Blocks { get; } = new();
        public int Calls => Blocks.Count;

        public void Render(Span<float> interleaved, int frames)
        {
            if (Throw) throw new InvalidOperationException("rendu en panne (test)");
            Blocks.Add(frames);
            interleaved.Fill(_value);
        }
    }
}
