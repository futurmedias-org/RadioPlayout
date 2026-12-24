using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Tests.Automation;

/// <summary>
/// Garde-fou d'endurance : le serveur a l'antenne avec une grosse playlist ne doit pas produire des dizaines de Mo de
/// dechets par seconde (mesure jalon 8 : GC serveur, budget gen0 de plusieurs centaines de Mo, working set qui gonfle).
/// On mesure le debit d'allocation du processus pendant que l'automation joue avec 400 elements en attente.
/// </summary>
[CollectionDefinition("Allocation budget", DisableParallelization = true)]
public sealed class AllocationBudgetCollection { }

/// <remarks>GC.GetTotalAllocatedBytes est global au processus : cette collection ne s'execute jamais en parallele des autres tests.</remarks>
[Collection("Allocation budget")]
public sealed class AllocationBudgetTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly ITestOutputHelper _out;
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;
    private readonly Playlist _playlist = new();

    public AllocationBudgetTests(ITestOutputHelper output)
    {
        _out = output;
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("test");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 20));
    }

    public void Dispose() => _audio.Dispose();

    [Fact]
    public async Task Automation_with_400_pending_entries_allocates_less_than_2_MB_per_second()
    {
        for (int i = 0; i < 400; i++)
        {
            int ms = 4000;
            _playlist.Append(new PlaylistEntry { Title = "item " + i, Artist = "test", FilePath = $"const:0.3:{Fmt.SampleRate * 4}", DurationMs = ms, Cues = new CuePointsDto(0, ms, null, null, ms - 150, null, null, 0), FadeOutMs = 100 });
        }
        var tap = _bus.AddTap("enc", 4);
        using var engine = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 3, CheckFilesExist: false)) { Mode = PlayoutMode.Auto };
        engine.Start();
        engine.PlayNext();
        var sink = new float[9600];
        await Task.Delay(1000); // regime etabli
        long before = GC.GetTotalAllocatedBytes(precise: true);
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed < TimeSpan.FromSeconds(6)) { tap.Read(sink); await Task.Delay(20); }
        long after = GC.GetTotalAllocatedBytes(precise: true);
        double mbPerSec = (after - before) / 1_048_576.0 / sw.Elapsed.TotalSeconds;
        _out.WriteLine($"Allocation : {mbPerSec:F2} Mo/s pendant la lecture ({engine.Snapshot().Entries.Count(e => e.IsDone)} elements joues)");
        engine.Current.Should().NotBeNull("l'automation joue pendant la mesure");
        mbPerSec.Should().BeLessThan(2.0);
    }
}
