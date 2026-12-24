using FluentAssertions;
using Radio.Audio.Players;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Voix posee pendant un element et baisse sous un voice track pose avant / apres (complement ADR-0014 du 2026-10-01), rejouees sur le vrai
/// moteur en simulation deterministe : depart a l'heure, baisse, debordement, coupures (stop, fondu, PLAY NEXT, heure fixe), prechargement,
/// reprise, fichier illisible, temps d'antenne, as-run, modifications a chaud.
/// </summary>
public sealed class VoiceOverlayEngineTests
{
    private const float Host = 0.5f;
    private const float Voice = 0.25f;
    private static readonly float Ducked = Host * MathF.Pow(10f, -12f / 20f); // 0.1256

    [Fact]
    public void Voice_plays_at_its_offset_over_the_ducked_host_and_adds_no_air_time()
    {
        using var sim = new OverlaySimulation();
        var host = OverlaySimulation.Item("A", 4.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1500, lengthMs: 1000);
        var a = sim.Add(host);
        var b = sim.Add(OverlaySimulation.Item("B", 2.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(5));

        sim.At(1.0).Should().BeApproximately(Host, 1e-4f, "avant la baisse, l'hote seul");
        sim.At(1.4).Should().BeInRange(Ducked + 0.01f, Host - 0.01f, "la baisse descend en 200 ms avant la voix");
        sim.At(1.5).Should().BeApproximately(Ducked + Voice, 1e-3f, "la voix part a 1,5 s sur l'hote baisse de 12 dB");
        sim.At(2.4).Should().BeApproximately(Ducked + Voice, 1e-3f);
        sim.At(2.6).Should().BeInRange(Ducked + 0.01f, Host - 0.01f, "remontee de 200 ms apres la voix");
        sim.At(3.0).Should().BeApproximately(Host, 1e-4f);
        sim.ChangeAfter(1.0).Should().BeApproximately(1.3, 0.002, "la descente commence 200 ms avant la voix");
        sim.ChangeAfter(3.0).Should().BeApproximately(4.0, 0.002, "le suivant part a la fin de l'hote, comme sans voix : aucun temps d'antenne ajoute");
        sim.At(4.5).Should().BeApproximately(0.3f, 1e-4f, "le suivant n'est pas baisse");

        sim.OverlayEvents.Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Ended);
        sim.OverlayEvents[0].Host.Id.Should().Be(a.Id);
        sim.OverlayEvents[1].Played.TotalMilliseconds.Should().BeApproximately(1000, 25);
        sim.Events.Should().NotContain(e => e.Entry.Kind == ItemKind.Voicetrack, "la voix n'est pas une ligne : le titre a l'antenne ne change pas");
        sim.Incidents.Should().BeEmpty();
        a.AirLength.Should().Be(TimeSpan.FromSeconds(4), "une voix posee n'ajoute aucun temps d'antenne");
        sim.Playlist.Snapshot().First(e => e.Id == b.Id).Status.Should().Be(EntryStatus.Playing);
    }

    [Fact]
    public void Voice_longer_than_the_rest_of_its_host_plays_out_and_the_next_is_not_ducked()
    {
        using var sim = new OverlaySimulation();
        var host = OverlaySimulation.Item("A", 2.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1500, lengthMs: 1500);
        sim.Add(host);
        sim.Add(OverlaySimulation.Item("B", 3.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(4));

        sim.At(1.8).Should().BeApproximately(Ducked + Voice, 1e-3f);
        sim.At(2.5).Should().BeApproximately(0.3f + Voice, 1e-3f, "la voix continue seule sur le suivant, qui reste a son niveau");
        sim.At(3.2).Should().BeApproximately(0.3f, 1e-4f, "fin de la voix a 3,0 s");
        sim.OverlayEvents.Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Ended);
        sim.Players.Where(p => p.State == PlayerState.Playing).Should().OnlyContain(p => p.DuckGain == 1f, "aucun player n'est baisse apres la voix");
    }

    [Fact]
    public void Stopping_the_host_cuts_its_voice_in_300_ms()
    {
        using var sim = new OverlaySimulation(PlayoutMode.Live);
        var host = OverlaySimulation.Item("A", 6.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 3000);
        var a = sim.Add(host);
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(2));
        sim.At(1.9).Should().BeApproximately(Ducked + Voice, 1e-3f);

        sim.Engine.StopEntry(a.Id);
        sim.Run(TimeSpan.FromSeconds(1));

        sim.At(2.1).Should().BeLessThan(Voice + 1e-3f, "l'hote est coupe sec, la voix descend");
        sim.At(2.45).Should().Be(0f, "la voix est eteinte en 300 ms");
        sim.OverlayEvents.Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Cut);
        sim.Events.Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == a.Id);
    }

    [Fact]
    public void Fading_the_host_before_the_offset_never_starts_the_voice()
    {
        using var sim = new OverlaySimulation(PlayoutMode.Live);
        var host = OverlaySimulation.Item("A", 6.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 2000);
        var a = sim.Add(host);
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(0.5));
        sim.Engine.FadeEntry(a.Id, TimeSpan.FromSeconds(1.5)); // le fondu traverse l'instant de la voix
        sim.Run(TimeSpan.FromSeconds(3));

        sim.OverlayEvents.Should().BeEmpty("une voix dont l'hote part en fondu avant elle ne part jamais");
        sim.Output.Skip((int)(2.1 * OverlaySimulation.Fmt.SampleRate)).Should().OnlyContain(v => v == 0f);
    }

    [Fact]
    public void Skipping_the_host_before_it_starts_frees_its_preloaded_voice()
    {
        using var sim = new OverlaySimulation();
        sim.Add(OverlaySimulation.Item("A", 1.0));
        var host = OverlaySimulation.Item("B", 3.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 500, lengthMs: 1000);
        var b = sim.Add(host);
        var c = sim.Add(OverlaySimulation.Item("C", 2.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(0.4));
        sim.Players.Should().Contain(p => p.CurrentItem != null && p.CurrentItem.Path == host.Overlay.FilePath, "la voix est prechargee avec son hote");

        sim.Engine.SkipNext();
        sim.Run(TimeSpan.FromSeconds(2.5));

        sim.OverlayEvents.Should().BeEmpty();
        sim.Playlist.Snapshot().First(e => e.Id == b.Id).Status.Should().Be(EntryStatus.Skipped);
        sim.At(1.5).Should().BeApproximately(0.3f, 1e-4f, "C passe a la place, sans baisse ni voix");
    }

    [Fact]
    public void PlayNext_during_a_voice_cuts_it_and_starts_the_next_at_full_level()
    {
        using var sim = new OverlaySimulation(PlayoutMode.Assist);
        var host = OverlaySimulation.Item("A", 6.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 3000);
        sim.Add(host);
        sim.Add(OverlaySimulation.Item("B", 4.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(2));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(1.5));

        sim.OverlayEvents.Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Cut);
        sim.At(3.0).Should().BeApproximately(0.3f, 1e-4f, "B seul, a son niveau : la voix et l'hote sont partis");
    }

    [Fact]
    public void Hard_time_cuts_the_voice_with_its_host()
    {
        using var sim = new OverlaySimulation();
        var host = OverlaySimulation.Item("A", 8.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 4000);
        sim.Add(host);
        var top = OverlaySimulation.Item("TOP", 3.0, level: 0.3f);
        top.Timing = EntryTiming.Hard;
        top.FixedTimeUtc = sim.T0.AddSeconds(2.5);
        sim.Add(top);
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(4));

        sim.OverlayEvents.Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Cut);
        sim.At(2.4).Should().BeApproximately(Ducked + Voice, 1e-3f);
        sim.At(3.2).Should().BeApproximately(0.3f, 1e-4f, "l'heure fixe seule : l'hote (fondu 200 ms) et la voix (300 ms) sont partis");
    }

    [Fact]
    public void Unreadable_voice_is_reported_and_the_host_plays_without_duck()
    {
        using var sim = new OverlaySimulation();
        var host = OverlaySimulation.Item("A", 3.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 1000, path: "bad");
        sim.Add(host);
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(2.5));

        sim.Incidents.Should().Contain(i => i.Kind == "fichier" && i.Message.Contains("Voix pendant"));
        sim.Output.Take((int)(2.5 * OverlaySimulation.Fmt.SampleRate)).Should().OnlyContain(v => Math.Abs(v - Host) < 1e-4f, "l'hote passe a son niveau, sans baisse");
        sim.OverlayEvents.Should().BeEmpty();
    }

    [Fact]
    public void Voice_not_ready_at_its_start_is_dropped_without_duck_and_reported_when_its_host_ends()
    {
        // Partage reseau lent : la voix met 800 ms (temps reel) a s'ouvrir, l'antenne simulee passe ses 3 s en quelques millisecondes.
        using var sim = new OverlaySimulation { WaitForVoices = false };
        var host = OverlaySimulation.Item("A", 3.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 1000, path: "slow:800:8000");
        sim.Add(host);
        sim.Add(OverlaySimulation.Item("B", 1.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(3.5));

        sim.Output.Take((int)(3.0 * OverlaySimulation.Fmt.SampleRate)).Should().OnlyContain(v => Math.Abs(v - Host) < 1e-4f, "ni baisse pour une voix pas prete, ni voix decalee");
        sim.At(3.2).Should().BeApproximately(0.3f, 1e-4f, "le suivant part a l'heure, a son niveau");
        sim.OverlayEvents.Should().BeEmpty();
        sim.Incidents.Should().ContainSingle(i => i.Kind == "fichier" && i.Message.Contains("Voix pendant") && i.Message.Contains("pas prête à son départ"));
    }

    [Fact]
    public void Resuming_past_the_offset_skips_the_voice_and_resuming_before_keeps_it_in_place()
    {
        // Reprise a +2 s dans un element dont la voix est a 1 s : la voix ne passe pas (incident), l'element joue a son niveau.
        using (var sim = new OverlaySimulation())
        {
            var host = OverlaySimulation.Item("A", 6.0);
            host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 1000);
            host.Timing = EntryTiming.Hard;
            host.FixedTimeUtc = sim.T0.AddSeconds(-2); // partie il y a 2 s : la reprise se fait a +2 s
            sim.Add(host);
            sim.Engine.ResumeAtCurrentTime(TimeSpan.Zero);
            sim.Run(TimeSpan.FromSeconds(2));
            sim.Incidents.Should().Contain(i => i.Kind == "reprise" && i.Message.Contains("Voix pendant"));
            sim.OverlayEvents.Should().BeEmpty();
            sim.At(1.0).Should().BeApproximately(Host, 1e-4f);
        }
        // Reprise a +1 s dans un element dont la voix est a 2,5 s : elle part 1,5 s apres la reprise.
        using (var sim = new OverlaySimulation())
        {
            var host = OverlaySimulation.Item("A", 6.0);
            host.Overlay = OverlaySimulation.Voice(offsetMs: 2500, lengthMs: 1000);
            host.Timing = EntryTiming.Hard;
            host.FixedTimeUtc = sim.T0.AddSeconds(-1);
            sim.Add(host);
            sim.Engine.ResumeAtCurrentTime(TimeSpan.Zero);
            sim.Run(TimeSpan.FromSeconds(3));
            sim.At(1.6).Should().BeApproximately(Ducked + Voice, 2e-3f);
            sim.OverlayEvents.Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Ended);
        }
    }

    [Fact]
    public void Pause_freezes_the_voice_with_its_host()
    {
        using var sim = new OverlaySimulation(PlayoutMode.Live);
        var host = OverlaySimulation.Item("A", 6.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 2000);
        sim.Add(host);
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(1.5));
        sim.Engine.Pause();
        sim.Run(TimeSpan.FromSeconds(1));
        sim.At(2.0).Should().Be(0f, "en pause, ni l'hote ni la voix ne sortent");
        sim.Engine.ResumePaused();
        sim.Run(TimeSpan.FromSeconds(0.5));
        sim.At(2.8).Should().BeApproximately(Ducked + Voice, 2e-3f, "la voix reprend avec son hote, toujours baisse");
    }

    [Fact]
    public void UpdateOverlay_moves_a_preloaded_voice_and_refuses_too_late_changes()
    {
        using var sim = new OverlaySimulation();
        var a = sim.Add(OverlaySimulation.Item("A", 1.0));
        var b = sim.Add(OverlaySimulation.Item("B", 4.0));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(0.3));
        // B est prechargee : la voix est posee a chaud, a 1 s dans B (2 s depuis le debut).
        sim.Engine.UpdateOverlay(b.Id, OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 500)).Should().BeNull();
        sim.Run(TimeSpan.FromSeconds(0.2));
        sim.Engine.UpdateOverlay(b.Id, OverlaySimulation.Voice(offsetMs: 2000, lengthMs: 500)).Should().BeNull("deplacement avant le depart");
        sim.Run(TimeSpan.FromSeconds(2.0));
        sim.At(2.2).Should().BeApproximately(Host, 1e-4f, "plus de voix a l'ancienne place");

        sim.Engine.UpdateOverlay(b.Id, OverlaySimulation.Voice(offsetMs: 500, lengthMs: 500)).Should().Contain("Trop tard");
        sim.Run(TimeSpan.FromSeconds(1.0));
        sim.At(3.2).Should().BeApproximately(Ducked + Voice, 2e-3f, "la voix a sa nouvelle place, le refus n'y a pas touche");
        sim.Engine.UpdateOverlay(a.Id, OverlaySimulation.Voice(offsetMs: 100, lengthMs: 500)).Should().Contain("déjà joué");
        var vt = sim.Add(OverlaySimulation.Item("VT", 2.0, kind: ItemKind.Voicetrack));
        sim.Engine.UpdateOverlay(vt.Id, OverlaySimulation.Voice(offsetMs: 100, lengthMs: 500)).Should().Contain("ne peut pas porter");
    }

    [Fact]
    public void Removing_a_voice_while_it_talks_cuts_it_and_the_host_comes_back_up()
    {
        using var sim = new OverlaySimulation(PlayoutMode.Live);
        var host = OverlaySimulation.Item("A", 6.0);
        host.Overlay = OverlaySimulation.Voice(offsetMs: 1000, lengthMs: 3000);
        var a = sim.Add(host);
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(2));
        sim.Engine.UpdateOverlay(a.Id, null).Should().BeNull();
        sim.Run(TimeSpan.FromSeconds(1));

        sim.At(2.6).Should().BeApproximately(Host, 1e-4f, "voix coupee, l'hote remonte en 300 ms");
        sim.OverlayEvents.Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Cut);
        sim.Playlist.Snapshot().First(e => e.Id == a.Id).Overlay.Should().BeNull();
    }

    // ------------------------------------------------------------------ voice track pose avant / apres : baisse des voisins

    [Fact]
    public void Previous_is_held_ducked_under_a_following_voice_track_then_released_when_the_next_starts()
    {
        using var sim = new OverlaySimulation();
        // A : 4 s, enchainement a 2 s (la voix part la), fondu de segue 1 s. VT : 2 s de voix, B lance sous la voix a 1 s. B : 3 s.
        var a = OverlaySimulation.Item("A", 4.0, segueBeforeEndMs: 2000, fadeMs: 1000);
        sim.Add(a);
        var vt = OverlaySimulation.Item("VT", 2.0, level: Voice, kind: ItemKind.Voicetrack);
        vt.Cues = vt.Cues with { SegueMs = 1000 };
        vt.FadeOutMs = 0;
        vt.Duck = new VoiceDuckDto(-12, 200, 200);
        sim.Add(vt);
        sim.Add(OverlaySimulation.Item("B", 3.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(5));

        float duckedB = 0.3f * MathF.Pow(10f, -12f / 20f);
        sim.At(1.7).Should().BeApproximately(Host, 1e-4f);
        sim.ChangeAfter(1.7).Should().BeApproximately(1.8, 0.002, "A descend 200 ms avant la voix");
        sim.At(2.5).Should().BeApproximately(Ducked + Voice, 1e-3f, "A tenu baisse sous la voix (sans baisse, il aurait fondu en 1 s)");
        sim.At(2.95).Should().BeApproximately(Ducked + Voice, 1e-3f);
        sim.At(3.3).Should().BeApproximately(duckedB + Voice, 1e-3f, "B part baisse sous la voix, A s'est eteint en 200 ms");
        sim.At(4.3).Should().BeApproximately(0.3f, 1e-4f, "fin de la voix a 4 s : B remonte en 200 ms");
        sim.Events.Where(e => e.Kind == EntryEventKind.Ended).Select(e => e.Entry.Title).Should().StartWith(new[] { "A" }, "A finit en fin naturelle (extinction), pas en coupure");
    }

    [Fact]
    public void Voice_track_without_duck_keeps_the_previous_fade_and_a_full_level_next()
    {
        using var sim = new OverlaySimulation();
        sim.Add(OverlaySimulation.Item("A", 4.0, segueBeforeEndMs: 2000, fadeMs: 1000));
        var vt = OverlaySimulation.Item("VT", 2.0, level: Voice, kind: ItemKind.Voicetrack);
        vt.Cues = vt.Cues with { SegueMs = 1000 };
        sim.Add(vt);
        sim.Add(OverlaySimulation.Item("B", 3.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(4));

        sim.At(1.9).Should().BeApproximately(Host, 1e-4f, "pas de descente avant la voix");
        sim.At(2.95).Should().BeApproximately(Voice, 2e-3f, "A a fondu en 1 s a son segue, comme avant");
        sim.At(3.3).Should().BeApproximately(0.3f + Voice, 1e-3f, "B a son niveau sous la voix");
    }

    [Fact]
    public void Next_started_by_hand_during_a_ducking_voice_track_is_not_ducked()
    {
        using var sim = new OverlaySimulation(PlayoutMode.Auto);
        var vt = OverlaySimulation.Item("VT", 3.0, level: Voice, kind: ItemKind.Voicetrack);
        vt.Cues = vt.Cues with { SegueMs = 2500 };
        vt.Duck = new VoiceDuckDto(-12, 200, 200);
        sim.Add(vt);
        sim.Add(OverlaySimulation.Item("B", 4.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(1.0));
        sim.Engine.PlayNext(); // l'animateur lance B avant le segue du VT
        sim.Run(TimeSpan.FromSeconds(2.0));

        sim.At(2.5).Should().BeApproximately(0.3f, 1e-4f, "B a son niveau : la voix a ete coupee, rien ne justifie la baisse");
    }

    // ------------------------------------------------------------------ temps d'antenne et backtiming

    [Fact]
    public void Air_time_and_backtiming_ignore_overlays()
    {
        var withVoice = OverlaySimulation.Item("A", 180);
        var without = OverlaySimulation.Item("A", 180);
        withVoice.Overlay = OverlaySimulation.Voice(offsetMs: 170_000, lengthMs: 30_000);
        withVoice.AirLength.Should().Be(without.AirLength);

        var now = new DateTime(2026, 10, 1, 14, 0, 0, DateTimeKind.Utc);
        List<PlaylistEntry> Plan(bool voice)
        {
            var list = new List<PlaylistEntry> { OverlaySimulation.Item("A", 180), OverlaySimulation.Item("B", 200), OverlaySimulation.Item("C", 150) };
            if (voice) list[0].Overlay = OverlaySimulation.Voice(offsetMs: 170_000, lengthMs: 30_000);
            Backtiming.Compute(list, now, null, new BacktimingOptions());
            return list;
        }
        Plan(true).Select(e => e.ScheduledAtUtc).Should().Equal(Plan(false).Select(e => e.ScheduledAtUtc));
    }
}
