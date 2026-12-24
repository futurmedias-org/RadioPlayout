using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation.Cartwall;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Moteur de cartwall sur horloge logicielle (10 ms) et fichiers WAV reels decodes par FFmpeg (ignore sans ffmpeg).</summary>
public sealed class CartwallEngineTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-cart-" + Guid.NewGuid().ToString("N"));
    private AudioEngine? _audio;
    private Radio.Audio.Mixing.MixBus? _bus;
    private long _blocks;

    public CartwallEngineTests()
    {
        if (_ffmpeg is null) return;
        Directory.CreateDirectory(_dir);
        for (int i = 0; i < 6; i++) Wav(Path.Combine(_dir, $"jingle{i}.wav"), 1.5, 0.3f, 300 + 100 * i);
        var backend = new NullAudioBackend();
        backend.Tap = (buf, frames) => { if (buf[0] != 0f || buf[2] != 0f) Interlocked.Increment(ref _blocks); };
        _audio = new AudioEngine(Fmt, backend, new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(MaxPlayersPerBus: 32, PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("carts");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose()
    {
        _audio?.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private CartwallLayout Layout(int cells = 6, CartwallMode mode = CartwallMode.Solo)
    {
        var l = CartwallLayout.Default(2, 4, 3);
        l.Mode = mode;
        for (int i = 0; i < cells; i++)
            l.Pages[0].Set(CartCell.Empty(i) with { Label = "J" + i, FilePath = Path.Combine(_dir, $"jingle{i}.wav"), DurationMs = 1500, FadeOutMs = 100 });
        l.Pages[1].Set(CartCell.Empty(0) with { Label = "P0", FilePath = Path.Combine(_dir, "jingle0.wav"), DurationMs = 1500 });
        l.Pages[1].Set(CartCell.Empty(1) with { Label = "manquant", FilePath = Path.Combine(_dir, "nexiste-pas.wav") });
        return l;
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(10); }
    }

    [SkippableFact]
    public async Task Cells_are_preloaded_and_a_trigger_starts_within_50_ms()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        using var cw = new CartwallEngine(_audio!, _bus!);
        cw.Load(Layout());
        await WaitUntil(() => Enumerable.Range(0, 6).All(i => cw.Status(i).State == CartState.Ready), 5, "6 cellules pretes");
        cw.Status(6).State.Should().Be(CartState.Empty);

        var latencies = new List<double>();
        for (int i = 0; i < 6; i++)
        {
            cw.Trigger(i);
            cw.Status(i).State.Should().Be(CartState.Playing, "l'etat bascule immediatement");
            await WaitUntil(() => cw.LastTriggerLatencyMs > 0 && cw.Status(i).PositionMs > 0, 2, "premiere frame rendue");
            latencies.Add(cw.LastTriggerLatencyMs);
            await Task.Delay(120);
        }
        latencies.Max().Should().BeLessThan(50, "declenchement < 50 ms (bloc de 10 ms + un tick)");
        Interlocked.Read(ref _blocks).Should().BeGreaterThan(0, "du son est bien sorti sur le bus");
    }

    [SkippableFact]
    public async Task Solo_fades_the_others_and_mix_layers_them()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        using var cw = new CartwallEngine(_audio!, _bus!);
        cw.Load(Layout(mode: CartwallMode.Solo));
        await WaitUntil(() => cw.Status(0).State == CartState.Ready && cw.Status(1).State == CartState.Ready, 5, "prets");
        cw.Trigger(0);
        await Task.Delay(100);
        cw.Trigger(1);
        await WaitUntil(() => cw.Status(0).State == CartState.Ready, 3, "la cellule 0 est fondue puis rechargee");
        cw.Status(1).State.Should().Be(CartState.Playing);

        cw.Mode = CartwallMode.Mix;
        cw.Trigger(0);
        await Task.Delay(150);
        cw.Status(0).State.Should().Be(CartState.Playing);
        cw.Status(1).State.Should().Be(CartState.Playing, "en MIX les deux jouent");
        cw.StopAll(fade: false);
        await WaitUntil(() => cw.Status(0).State == CartState.Ready && cw.Status(1).State == CartState.Ready, 3, "tout est recharge apres STOP");
    }

    [SkippableFact]
    public async Task Trigger_on_a_playing_cell_stops_it_and_it_reloads_for_the_next_hit()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        using var cw = new CartwallEngine(_audio!, _bus!);
        cw.Load(Layout());
        await WaitUntil(() => cw.Status(2).State == CartState.Ready, 5, "prete");
        cw.Trigger(2);
        await Task.Delay(200);
        cw.Status(2).RemainingMs.Should().BeLessThan(1400);
        cw.Trigger(2); // arret avec fondu de 100 ms
        await WaitUntil(() => cw.Status(2).State == CartState.Ready, 3, "rechargee");
        cw.Trigger(2);
        await WaitUntil(() => cw.Status(2).PositionMs > 0, 2, "rejoue");
        // Fin naturelle : rechargement automatique
        await WaitUntil(() => cw.Status(2).State == CartState.Ready, 4, "fin puis rechargement");
    }

    [SkippableFact]
    public async Task Page_switch_reloads_cells_and_keeps_what_is_playing()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        using var cw = new CartwallEngine(_audio!, _bus!);
        var incidents = new List<string>();
        cw.Incident += i => incidents.Add(i.Message);
        var layout = Layout();
        cw.Load(layout);
        await WaitUntil(() => cw.Status(3).State == CartState.Ready, 5, "prete");
        cw.Trigger(3);
        await Task.Delay(100);
        cw.SelectPage(layout.Pages[1].Id);
        cw.ActivePage!.Name.Should().Be("PAGE 2");
        cw.Status(3).State.Should().Be(CartState.Empty, "la case 3 de la page 2 est vide : le jingle de la page 1 n'y est pas affiche");
        await WaitUntil(() => cw.Status(0).State == CartState.Ready, 5, "cellule 0 de la page 2 prete");
        cw.Status(1).State.Should().Be(CartState.Error, "fichier manquant");
        incidents.Should().Contain(m => m.Contains("manquant"));
        cw.Status(2).State.Should().Be(CartState.Empty);
        cw.SelectPage(layout.Pages[0].Id);
        cw.Status(3).State.Should().Be(CartState.Playing, "un jingle lance ne s'arrete pas quand on change d'onglet : de retour sur sa page, il y joue encore");
        cw.Trigger(3);
        await WaitUntil(() => cw.Status(3).State == CartState.Ready, 3, "la case l'arrete (fondu) puis se recharge");
    }

    [SkippableFact]
    public async Task Two_walls_preload_their_own_pages_play_side_by_side_and_solo_spans_both()
    {
        Skip.If(_ffmpeg is null, "ffmpeg absent");
        using var cw = new CartwallEngine(_audio!, _bus!);
        var layout = Layout(mode: CartwallMode.Mix);
        cw.Load(layout);
        cw.SelectPage(layout.Pages[1].Id, wall: 1);
        cw.PageOn(1)!.Name.Should().Be("PAGE 2");
        cw.ActivePage!.Name.Should().Be(layout.Pages[0].Name, "le mur 0 garde sa page");
        await WaitUntil(() => cw.Status(0).State == CartState.Ready && cw.Status(0, wall: 1).State == CartState.Ready, 5, "les deux murs prets");
        cw.Status(1, wall: 1).State.Should().Be(CartState.Error, "fichier manquant sur la page 2");

        cw.Trigger(0);
        cw.Trigger(0, wall: 1);
        cw.Status(0).State.Should().Be(CartState.Playing);
        cw.Status(0, wall: 1).State.Should().Be(CartState.Playing, "en MIX les deux murs jouent ensemble");

        cw.Mode = CartwallMode.Solo;
        cw.Trigger(2);
        cw.Status(2).State.Should().Be(CartState.Playing);
        // Le mur 1 passe a la page 1 pendant que la case 2 joue sur le mur 0 : meme page, meme case, un seul son, un seul etat.
        var page2 = layout.Pages[1].Id;
        cw.SelectPage(layout.Pages[0].Id, wall: 1);
        cw.Status(2, wall: 1).State.Should().Be(CartState.Playing, "la case qui joue se voit sur les deux murs qui montrent sa page");
        cw.Trigger(2, wall: 1);
        await WaitUntil(() => cw.Status(2).State == CartState.Ready, 3, "l'arreter depuis l'autre mur l'arrete");
        await WaitUntil(() => cw.Status(0).State == CartState.Ready, 3, "en SOLO, ce qui jouait sur le mur 0 a ete fondu");
        cw.SelectPage(page2, wall: 1);
        await WaitUntil(() => cw.Status(0, wall: 1).State == CartState.Ready, 3, "et ce qui jouait sur le mur 1 aussi (fondu, puis rechargee)");
        cw.StopAll(fade: false);
    }

    [Fact]
    public void Layout_round_trips_through_json_and_rejects_unknown_versions()
    {
        var l = CartwallLayout.Default(1, 6, 4);
        l.Mode = CartwallMode.Mix;
        l.Pages[0].Set(CartCell.Empty(5) with { Label = "Météo", Color = "#38B2AC", FilePath = @"C:\a\b.wav", DurationMs = 4200, Cues = new CuePointsDto(100, 4100, null, null, null, null, null, -2f), FadeOutMs = 250, Loop = true, Kind = ItemKind.News });
        var back = CartwallLayout.FromJson(l.ToJson());
        back.Mode.Should().Be(CartwallMode.Mix);
        back.Pages[0].Capacity.Should().Be(24);
        var c = back.Pages[0].Cell(5);
        c.Label.Should().Be("Météo");
        c.Cues.GainDb.Should().Be(-2f);
        c.Loop.Should().BeTrue();
        back.Pages[0].Cell(4).HasContent.Should().BeFalse();
        CartwallLayout.HotkeyFor(0).Should().Be("F1");
        CartwallLayout.HotkeyFor(12).Should().Be("Maj+F1");
        CartwallLayout.HotkeyFor(24).Should().BeNull();
        var act = () => CartwallLayout.FromJson("{\"version\":7,\"pages\":[]}");
        act.Should().Throw<InvalidDataException>();
    }

    private static void Wav(string path, double seconds, float amplitude, double freq)
    {
        int rate = 48000, frames = (int)(rate * seconds);
        using var w = new BinaryWriter(File.Create(path));
        int dataBytes = frames * 4;
        w.Write("RIFF"u8); w.Write(36 + dataBytes); w.Write("WAVE"u8);
        w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)2); w.Write(rate); w.Write(rate * 4); w.Write((short)4); w.Write((short)16);
        w.Write("data"u8); w.Write(dataBytes);
        for (int n = 0; n < frames; n++) { short v = (short)(Math.Sin(2 * Math.PI * freq * n / rate) * amplitude * 32767); w.Write(v); w.Write(v); }
    }
}
