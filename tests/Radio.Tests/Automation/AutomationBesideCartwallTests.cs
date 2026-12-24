using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Studio local : l'automation et le cartwall tournent sur le meme moteur audio. Quand ils se partageaient une seule file d'evenements, le cartwall en prenait la plupart : STOP coupait
/// le son, mais la ligne restait « a l'antenne » faute d'evenement de fin. Horloge logicielle, decodeur synthetique.
/// </summary>
public sealed class AutomationBesideCartwallTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _air;
    private readonly CartwallEngine _cartwall;
    private readonly Playlist _playlist = new();

    public AutomationBesideCartwallTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _air = _audio.CreateBus("air");
        var carts = _audio.CreateBus("carts");
        _audio.OpenOutput(_air, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        _audio.OpenOutput(carts, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        _cartwall = new CartwallEngine(_audio, carts);
    }

    public void Dispose()
    {
        _cartwall.Dispose();
        _audio.Dispose();
    }

    private AutomationEngine Engine(PlayoutMode mode) => new(_audio, _air, _playlist, null, new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false)) { Mode = mode };

    private PlaylistEntry Add(double seconds)
    {
        int ms = (int)(seconds * 1000);
        return _playlist.Append(new PlaylistEntry
        {
            Title = $"item {seconds}s",
            Artist = "test",
            FilePath = $"const:0.5:{(int)(Fmt.SampleRate * seconds)}",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, Math.Max(0, ms - 150), null, null, 0),
            FadeOutMs = 100,
        });
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(5); }
    }

    [Fact]
    public async Task Every_stop_ends_its_line_with_the_cartwall_running()
    {
        using var engine = Engine(PlayoutMode.Live);
        engine.Start();
        for (int i = 0; i < 15; i++)
        {
            var entry = Add(30);
            engine.PlayNext();
            await WaitUntil(() => _playlist.Snapshot().Single(e => e.Id == entry.Id).Status == EntryStatus.Playing, 5, $"depart de la ligne {i}");
            engine.StopAll();
            await WaitUntil(() => _playlist.Snapshot().Single(e => e.Id == entry.Id).Status == EntryStatus.Played, 5, $"STOP de la ligne {i} : le son est coupe, la ligne doit finir");
            // L'instantane suit au tour de boucle d'apres : c'est lui que l'ecran lit.
            await WaitUntil(() => engine.Snapshot().Current is null, 5, $"la ligne {i} ne doit plus etre la ligne en cours");
        }
    }

    [Fact]
    public async Task Auto_chains_to_the_end_with_the_cartwall_running()
    {
        for (int i = 0; i < 6; i++) Add(0.5);
        using var engine = Engine(PlayoutMode.Auto);
        engine.Start();
        engine.PlayNext();

        await WaitUntil(() => _playlist.Snapshot().All(e => e.Status == EntryStatus.Played), 15, "les six elements doivent s'enchainer jusqu'au bout");
    }
}
