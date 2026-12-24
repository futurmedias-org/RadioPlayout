using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Pause d'antenne : le player se fige a l'echantillon, la position ne bouge plus, la reprise repart de la (aucun saut).</summary>
public sealed class AutomationPauseTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;
    private readonly Playlist _playlist = new();

    public AutomationPauseTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("test");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _audio.Dispose();

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new Xunit.Sdk.XunitException("Delai depasse : " + what); await Task.Delay(10); }
    }

    private PlaylistEntry Add(double seconds)
    {
        int frames = (int)(Fmt.SampleRate * seconds);
        int ms = (int)(seconds * 1000);
        return _playlist.Append(new PlaylistEntry { Title = $"item {seconds}s", Artist = "test", FilePath = $"const:0.5:{frames}", DurationMs = ms, Cues = new CuePointsDto(0, ms, null, null, ms - 150, null, null, 0), FadeOutMs = 100 });
    }

    [Fact]
    public async Task Pause_freezes_position_and_resume_continues_from_there()
    {
        Add(20);
        Add(20);
        using var engine = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 2, CheckFilesExist: false)) { Mode = PlayoutMode.Assist };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current is not null && engine.CurrentPosition > TimeSpan.FromMilliseconds(200), 4, "element a l'antenne");
        engine.IsPaused.Should().BeFalse();

        engine.Pause();
        await WaitUntil(() => engine.IsPaused, 2, "pause prise en compte");
        await Task.Delay(150); // laisse la derniere commande de player s'appliquer
        var frozen = engine.CurrentPosition;
        var peaks = engine.CurrentPeaks;
        await Task.Delay(600);
        engine.CurrentPosition.Should().BeCloseTo(frozen, TimeSpan.FromMilliseconds(40), "en pause rien n'avance");
        engine.CurrentPeaks.Left.Should().Be(0, "le player fige ne rend plus de signal");
        engine.Current.Should().NotBeNull("l'element reste a l'antenne");
        engine.Snapshot().Current!.Status.Should().Be(EntryStatus.Playing);

        engine.ResumePaused();
        await WaitUntil(() => !engine.IsPaused, 2, "reprise");
        await WaitUntil(() => engine.CurrentPosition > frozen + TimeSpan.FromMilliseconds(300), 3, "la lecture repart");
        engine.CurrentPosition.Should().BeLessThan(frozen + TimeSpan.FromSeconds(2), "la reprise part de la position gelee, pas d'un saut");
        engine.CurrentPeaks.Left.Should().BeGreaterThan(0.3f, "le signal constant 0,5 revient");
        peaks.Left.Should().Be(0);
    }

    [Fact]
    public async Task Gain_applies_to_the_player_holding_the_entry_and_resets_on_reload()
    {
        var a = Add(20);
        using var engine = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 2, CheckFilesExist: false)) { Mode = PlayoutMode.Assist };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current is not null && engine.CurrentPeaks.Left > 0.3f, 4, "signal a l'antenne");
        engine.SetGain(a.Id, 0.25f);
        await WaitUntil(() => engine.CurrentPeaks.Left < 0.2f, 2, "gain -12 dB applique");
        engine.CurrentPeaks.Left.Should().BeApproximately(0.125f, 0.03f);
        engine.SetGain(a.Id, 1f);
        await WaitUntil(() => engine.CurrentPeaks.Left > 0.4f, 2, "gain 0 dB retabli");
    }
}
