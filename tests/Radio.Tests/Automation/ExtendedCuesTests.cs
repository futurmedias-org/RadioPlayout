using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Players;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Regles des marqueurs etendus (contrat 1.1) : intro 2/3, hook, boucle, ancre.</summary>
public sealed class CueRulesExtendedTests
{
    private static CuePointsDto Base() => new(1000, 180_000, 8000, 170_000, 175_000, null, null, 0);

    [Fact]
    public void Extended_markers_are_optional_and_validate_in_order()
    {
        CueRules.Validate(Base(), 185_000).Should().BeEmpty();
        var ok = Base() with { Intro2Ms = 12_000, Intro3Ms = 16_000, HookInMs = 60_000, HookOutMs = 70_000, HookFadeMs = 1500, LoopInMs = 20_000, LoopOutMs = 28_000, AnchorMs = 1500 };
        CueRules.Validate(ok, 185_000).Should().BeEmpty();

        CueRules.Validate(Base() with { Intro2Ms = 5000 }, 185_000).Should().ContainSingle(e => e.Contains("Intro 2"));
        CueRules.Validate(Base() with { Intro2Ms = 12_000, Intro3Ms = 11_000 }, 185_000).Should().ContainSingle(e => e.Contains("Intro 3"));
        CueRules.Validate(Base() with { HookInMs = 60_000 }, 185_000).Should().Contain(e => e.Contains("hook demande"));
        CueRules.Validate(Base() with { HookInMs = 60_000, HookOutMs = 59_000 }, 185_000).Should().Contain(e => e.Contains("fin du hook"));
        CueRules.Validate(Base() with { LoopInMs = 20_000, LoopOutMs = 20_050 }, 185_000).Should().Contain(e => e.Contains("100 ms"));
        CueRules.Validate(Base() with { AnchorMs = 500 }, 185_000).Should().ContainSingle(e => e.Contains("ancre"));
        CueRules.Validate(Base() with { AnchorMs = 181_000 }, 185_000).Should().ContainSingle(e => e.Contains("ancre"));
    }

    [Fact]
    public void Effective_prefers_manual_extended_markers_and_old_clients_still_compile()
    {
        var auto = Base() with { HookInMs = 60_000, HookOutMs = 70_000 };
        var manual = ManualCuesDto.Empty with { HookInMs = 90_000, HookOutMs = 100_000, AnchorMs = 2000 };
        var e = CueRules.Effective(auto, manual, 185_000);
        e.HookInMs.Should().Be(90_000);
        e.HookOutMs.Should().Be(100_000);
        e.AnchorMs.Should().Be(2000);
        e.Intro2Ms.Should().BeNull();
        // Un client 1.0 construit toujours ses DTO avec 8 arguments : les nouveaux champs restent null.
        new CuePointsDto(0, 1000, null, null, null, null, null, 0).AnchorMs.Should().BeNull();
        ContractVersion.Full.Should().Be("1.39");
    }

    [Fact]
    public void Intro_points_are_relative_to_cue_in_sorted_and_deduplicated()
    {
        var c = Base() with { Intro3Ms = 16_000, Intro2Ms = 12_000 };
        CueRules.IntroPointsFromCueIn(c).Should().Equal(7000, 11_000, 15_000);
        CueRules.IntroPointsFromCueIn(Base() with { IntroEndMs = null }).Should().BeEmpty();
        CueRules.IntroPointsFromCueIn(Base() with { Intro2Ms = 8000 }).Should().Equal(new[] { 7000 }, "un doublon ne compte qu'une fois");
    }

    [Fact]
    public void Anchor_offset_is_zero_without_anchor_and_measured_from_cue_in()
    {
        CueRules.AnchorOffsetMs(Base()).Should().Be(0);
        CueRules.AnchorOffsetMs(Base() with { AnchorMs = 3500 }).Should().Be(2500);
        CueRules.AnchorOffsetMs(Base() with { AnchorMs = 500 }).Should().Be(0, "une ancre avant le cue-in est ignoree");
        var e = new PlaylistEntry { DurationMs = 185_000, Cues = Base() with { AnchorMs = 3500 }, Timing = EntryTiming.Hard, FixedTimeUtc = new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc) };
        e.HardStartUtc.Should().Be(new DateTime(2026, 9, 21, 9, 59, 57, 500, DateTimeKind.Utc));
        e.HasLoop.Should().BeFalse("un titre musical ne boucle jamais, meme avec des marqueurs de boucle");
    }

    [Fact]
    public void Loop_is_only_effective_for_beds_with_a_coherent_region()
    {
        var bed = new PlaylistEntry { Kind = ItemKind.Bed, DurationMs = 30_000, Cues = new CuePointsDto(0, 30_000, null, null, null, null, null, 0, LoopInMs: 5000, LoopOutMs: 15_000) };
        bed.HasLoop.Should().BeTrue();
        new PlaylistEntry { Kind = ItemKind.Bed, DurationMs = 30_000, Cues = new CuePointsDto(0, 30_000, null, null, null, null, null, 0, LoopInMs: 5000, LoopOutMs: 5050) }.HasLoop.Should().BeFalse();
        new PlaylistEntry { Kind = ItemKind.Bed, DurationMs = 30_000, Cues = new CuePointsDto(0, 30_000, null, null, null, null, null, 0) }.HasLoop.Should().BeFalse();
    }
}

/// <summary>Le player boucle un tapis entre LoopIn et LoopOut sans jamais se terminer de lui-meme.</summary>
public sealed class PlayerLoopTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _engine;
    private readonly Radio.Audio.Mixing.MixBus _bus;

    public PlayerLoopTests()
    {
        _engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _engine.CreateBus("loop");
        _engine.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _engine.Dispose();

    [Fact]
    public void Looping_item_keeps_playing_past_its_file_length()
    {
        // Fichier d'1 s ; boucle 200 ms -> 600 ms. Sans boucle il serait termine en ~1 s.
        var player = _engine.CreatePlayer(_bus);
        var item = new PlayerItem("const:0.5:48000", TimeSpan.Zero, TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(1), TimeSpan.Zero,
            LoopIn: TimeSpan.FromMilliseconds(200), LoopOut: TimeSpan.FromMilliseconds(600));
        item.HasLoop.Should().BeTrue();
        player.Load(item);
        player.WaitReady(TimeSpan.FromSeconds(2)).Should().BeTrue();
        player.Play();
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed < TimeSpan.FromMilliseconds(2200)) Thread.Sleep(20);
        player.State.Should().Be(PlayerState.Playing, "la boucle ne se termine pas seule");
        player.Position.Should().BeGreaterThan(TimeSpan.FromMilliseconds(1500), "le temps d'antenne depasse la longueur du fichier");
        player.Remaining.Should().BeNull("pas de fin connue en boucle");
        player.PeakLeft.Should().BeGreaterThan(0.4f, "le signal continue d'etre rendu");
        player.Stop();
    }

    [Fact]
    public void Item_without_loop_still_ends_normally()
    {
        var player = _engine.CreatePlayer(_bus);
        player.Load(new PlayerItem("const:0.5:24000", TimeSpan.Zero, TimeSpan.FromMilliseconds(500), TimeSpan.FromMilliseconds(500), TimeSpan.Zero));
        player.WaitReady(TimeSpan.FromSeconds(2)).Should().BeTrue();
        player.Play();
        var sw = Stopwatch.StartNew();
        while (player.State != PlayerState.Ended && sw.Elapsed < TimeSpan.FromSeconds(3)) Thread.Sleep(20);
        player.State.Should().Be(PlayerState.Ended);
    }
}

/// <summary>Ancre : l'element d'heure fixe demarre en avance de (ancre - cue-in) pour que l'ancre tombe pile sur l'heure.</summary>
public sealed class AnchorTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;
    private readonly Playlist _playlist = new();

    public AnchorTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("test");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _audio.Dispose();

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    private PlaylistEntry Add(double seconds, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null, int? anchorMs = null)
    {
        int frames = (int)(Fmt.SampleRate * seconds);
        int ms = (int)(seconds * 1000);
        return _playlist.Append(new PlaylistEntry
        {
            Title = $"item {seconds}s",
            Artist = "test",
            FilePath = $"const:0.5:{frames}",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, Math.Max(0, ms - 150), null, null, 0, AnchorMs: anchorMs),
            Timing = timing,
            FixedTimeUtc = fixedAt,
            FadeOutMs = 100,
        });
    }

    [Fact]
    public async Task Hard_time_with_anchor_starts_early_so_the_anchor_lands_on_the_hour()
    {
        Add(6);
        using var engine = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false)) { Mode = PlayoutMode.Auto };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current is not null, 3, "element long a l'antenne");
        var hardAt = DateTime.UtcNow.AddMilliseconds(1500);
        var top = Add(1, EntryTiming.Hard, hardAt, anchorMs: 400); // le "top" est 400 ms apres le debut du fichier
        PlaylistEntry Top() => _playlist.Snapshot().First(e => e.Id == top.Id);
        await WaitUntil(() => Top().Status == EntryStatus.Playing && Top().StartedAtUtc is not null, 4, "l'heure fixe doit demarrer");
        Top().StartedAtUtc!.Value.Should().BeCloseTo(hardAt.AddMilliseconds(-400), TimeSpan.FromMilliseconds(150));
    }

    [Fact]
    public void Backtiming_projects_the_anchored_start_not_the_fixed_time()
    {
        var now = new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);
        var hardAt = now.AddSeconds(60);
        var list = new List<PlaylistEntry>
        {
            new() { Id = 1, Title = "T1", DurationMs = 30_000, Cues = new CuePointsDto(0, 30_000, null, null, 27_000, null, null, 0) },
            new() { Id = 2, Title = "Top", DurationMs = 10_000, Timing = EntryTiming.Hard, FixedTimeUtc = hardAt, Cues = new CuePointsDto(0, 10_000, null, null, null, null, null, 0, AnchorMs: 5000) },
        };
        var result = Backtiming.Compute(list, now, null);
        list[1].ScheduledAtUtc.Should().Be(hardAt.AddSeconds(-5), "l'element part 5 s avant l'heure pour que l'ancre tombe dessus");
        result.Conflicts.Should().ContainSingle(c => c.Kind == ConflictKind.Gap).Which.Amount.Should().Be(TimeSpan.FromSeconds(28), "60 - 27 - 5");
    }
}

/// <summary>Detection du hook : la fenetre de 10 s la plus energique, hors intro et outro.</summary>
public sealed class HookDetectionTests
{
    private const int Rate = 48000;

    private static float[] Segment(double seconds, float amplitude)
    {
        int frames = (int)(Rate * seconds);
        var buf = new float[frames * 2];
        for (int n = 0; n < frames; n++)
        {
            float v = (float)(Math.Sin(2 * Math.PI * 440 * n / Rate) * amplitude);
            buf[n * 2] = v; buf[n * 2 + 1] = v;
        }
        return buf;
    }

    private static Radio.Audio.Analysis.CueDetection Detect(params float[][] parts)
    {
        var d = new Radio.Audio.Analysis.CueDetector(Rate, 2);
        foreach (var p in parts) d.Process(p, p.Length / 2);
        return d.Result();
    }

    [Fact]
    public void Hook_lands_on_the_loudest_ten_seconds()
    {
        // 10 s doux, 10 s fort (le refrain), 25 s moyen : le hook doit tomber dans la partie forte.
        var r = Detect(Segment(10, 0.03f), Segment(10, 0.3f), Segment(25, 0.1f));
        r.HookInMs.Should().NotBeNull();
        r.HookInMs!.Value.Should().BeInRange(9000, 12_000);
        (r.HookOutMs!.Value - r.HookInMs.Value).Should().Be(10_000);
        r.HookInMs.Value.Should().Be(r.HookInMs.Value / 1000 * 1000, "aligne sur la seconde");
    }

    [Fact]
    public void Short_items_get_no_hook()
    {
        var r = Detect(Segment(20, 0.2f));
        r.HookInMs.Should().BeNull("un jingle de 20 s n'a pas d'extrait a proposer");
        r.CueOutMs.Should().BeGreaterThan(19_000);
    }
}
