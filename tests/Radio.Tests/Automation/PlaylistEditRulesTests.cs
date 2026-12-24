using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Gardes de l'edition en direct de la playlist d'antenne (complement ADR-0008 du 2026-11-15) : la regle pure, puis le vrai
/// moteur en simulation deterministe (retrait du suivant arme a 200 ms de son enchainement).
/// </summary>
public sealed class PlaylistEditRulesTests
{
    private static readonly DateTime Now = new(2026, 11, 15, 14, 0, 0, DateTimeKind.Utc);

    private static PlaylistEntry Line(string title, double seconds, EntryStatus status = EntryStatus.Queued, string? screen = null,
        EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null)
    {
        int ms = (int)(seconds * 1000);
        return new PlaylistEntry
        {
            Title = title,
            Artist = "test",
            FilePath = "/m/" + title + ".flac",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, null, null, null, 0),
            Status = status,
            Screen = screen,
            Timing = timing,
            FixedTimeUtc = fixedAt,
        };
    }

    private static (Playlist Playlist, Dictionary<string, PlaylistEntry> ByTitle) Build(params PlaylistEntry[] lines)
    {
        var p = new Playlist();
        var map = new Dictionary<string, PlaylistEntry>();
        foreach (var l in lines) map[l.Title] = p.Append(l);
        return (p, map);
    }

    /// <summary>AUTO, la ligne a l'antenne finit dans <paramref name="remainingSeconds"/>.</summary>
    private static PlaylistEditContext Auto(double remainingSeconds, Func<long, bool>? committed = null)
        => new(Now, TimeSpan.FromSeconds(remainingSeconds), AutoChain: true, HardTimesFire: true, committed);

    [Fact]
    public void Removing_the_next_line_is_refused_under_twenty_seconds_and_allowed_before()
    {
        var (p, l) = Build(Line("Joue", 180, EntryStatus.Playing), Line("Suivant", 180, EntryStatus.Loaded), Line("Loin", 180));
        PlaylistEditRules.Refusal(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.Remove, Auto(19))
            .Should().Be("« Suivant » part dans moins de 20 secondes : il ne peut plus être retiré.");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.Remove, Auto(25)).Should().BeNull("Q12 : permis jusqu'à 20 s");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Loin"].Id, PlaylistEdit.Remove, Auto(1)).Should().BeNull("non-régression : une ligne lointaine se retire");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.Remove, new PlaylistEditContext(Now, TimeSpan.FromSeconds(5), AutoChain: false, HardTimesFire: true))
            .Should().BeNull("en ASSIST le suivant ne part pas tout seul : rien ne change");
    }

    [Fact]
    public void A_committed_line_is_refused_whatever_the_estimate()
    {
        var (p, l) = Build(Line("Joue", 180, EntryStatus.Playing), Line("Suivant", 180, EntryStatus.Loaded), Line("Loin", 180));
        var committed = Auto(120, id => id == l["Suivant"].Id);
        PlaylistEditRules.Refusal(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.Remove, committed)
            .Should().Be("« Suivant » est déjà en train de partir à l'antenne : il ne peut plus être retiré.");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.Move, committed, toIndex: 3).Should().Contain("ne peut plus être déplacé");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Loin"].Id, PlaylistEdit.MakeNext, committed)
            .Should().Be("« Suivant » est déjà en train de partir à l'antenne : plus rien ne peut passer avant lui.");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Loin"].Id, PlaylistEdit.MakeNext, Auto(120)).Should().BeNull("rien d'engagé, deux minutes devant");
        PlaylistEditRules.Evaluate(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.MakeNext, committed).Should().Be(new PlaylistEditVerdict(null, 1, null), "déjà en suivant : rien ne bouge, rien à refuser");
    }

    [Fact]
    public void In_live_or_assist_without_hard_times_a_top_can_be_played_next()
    {
        // Production 84ac79b : en ASSIST, « Jouer ensuite » un top puis PLAY NEXT. Le moteur ne tire pas l'heure : sa place ne compte pas.
        var (p, l) = Build(Line("Joue", 180, EntryStatus.Playing), Line("A", 180), Line("Top", 10, timing: EntryTiming.Hard, fixedAt: Now.AddMinutes(30)),
            Line("Souple", 180, timing: EntryTiming.Soft, fixedAt: Now.AddHours(1)));
        var live = new PlaylistEditContext(Now, TimeSpan.FromSeconds(120), AutoChain: false, HardTimesFire: false);
        PlaylistEditRules.Refusal(p.Snapshot(), l["Top"].Id, PlaylistEdit.MakeNext, live).Should().BeNull();
        PlaylistEditRules.Refusal(p.Snapshot(), l["Souple"].Id, PlaylistEdit.Move, live, toIndex: 1).Should().BeNull("rien n'enchaîne tout seul");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Top"].Id, PlaylistEdit.MakeNext, live with { HardTimesFire = true }).Should().Contain("calé à heure fixe", "ASSIST qui tire les heures fixes");
    }

    [Theory]
    [InlineData(PlayoutMode.Live, true)]
    [InlineData(PlayoutMode.Assist, false)]
    public void On_the_real_engine_a_top_is_played_next_when_the_engine_does_not_fire_it(PlayoutMode mode, bool hardTimesFireInAssist)
    {
        using var sim = new OverlaySimulation(mode, new AutomationOptions(PlayerCount: 3, CheckFilesExist: false, HardTimesFireInAssist: hardTimesFireInAssist));
        sim.Add(OverlaySimulation.Item("A", 20.0));
        sim.Add(OverlaySimulation.Item("B", 20.0));
        var top = OverlaySimulation.Item("Top", 5.0, level: 0.3f);
        top.Timing = EntryTiming.Hard;
        top.FixedTimeUtc = sim.T0.AddMinutes(30);
        var t = sim.Add(top);
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(2));
        var v = PlaylistEditRules.Apply(sim.Playlist, t.Id, PlaylistEdit.MakeNext, sim.Engine.EditContext());
        v.Allowed.Should().BeTrue(v.Refusal);
        sim.Playlist.Snapshot().Select(e => e.Title).Should().Equal("A", "Top", "B");
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(1));
        sim.Events.Should().Contain(e => e.Kind == EntryEventKind.Started && e.Entry.Id == t.Id, "PLAY NEXT lance le top");
    }

    [Fact]
    public void Moving_a_hard_or_soft_line_is_refused_when_the_engine_fires_or_chains_it()
    {
        var (p, l) = Build(Line("A", 180), Line("Fixe", 180, timing: EntryTiming.Hard, fixedAt: Now.AddHours(1)), Line("Souple", 180, timing: EntryTiming.Soft, fixedAt: Now.AddHours(2)), Line("B", 180));
        var ctx = new PlaylistEditContext(Now, null, AutoChain: true, HardTimesFire: true);
        PlaylistEditRules.Refusal(p.Snapshot(), l["Fixe"].Id, PlaylistEdit.Move, ctx, toIndex: 3)
            .Should().Be("« Fixe » est calé à heure fixe : c'est son heure qui décide de sa place, il ne se déplace pas.");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Souple"].Id, PlaylistEdit.MakeNext, ctx).Should().Contain("calé à heure souple");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Fixe"].Id, PlaylistEdit.Remove, ctx).Should().BeNull("le retrait d'une heure fixe lointaine reste permis");
        PlaylistEditRules.Refusal(p.Snapshot(), l["B"].Id, PlaylistEdit.Move, ctx, toIndex: 0).Should().BeNull();
    }

    [Fact]
    public void A_move_into_the_middle_of_a_screen_is_snapped_to_its_edge()
    {
        // 0 A, 1 Spot1, 2 Spot2, 3 Spot3, 4 B, 5 C (ecran « Écran pub H15 » = 1..3)
        var (p, l) = Build(Line("A", 180), Line("Spot1", 30, screen: "Écran pub H15"), Line("Spot2", 30, screen: "Écran pub H15"), Line("Spot3", 30, screen: "Écran pub H15"), Line("B", 180), Line("C", 180));
        var ctx = PlaylistEditContext.Idle(Now);

        // C remonte entre Spot1 et Spot2 : ramene avant l'ecran.
        var up = PlaylistEditRules.Evaluate(p.Snapshot(), l["C"].Id, PlaylistEdit.Move, ctx, toIndex: 2);
        up.Allowed.Should().BeTrue();
        up.Snapped.Should().Be("Écran pub H15");
        p.Move(l["C"].Id, up.Index).Should().BeTrue();
        p.Snapshot().Select(e => e.Title).Should().Equal("A", "C", "Spot1", "Spot2", "Spot3", "B");

        // A descend entre Spot2 et Spot3 : ramene apres l'ecran.
        var down = PlaylistEditRules.Evaluate(p.Snapshot(), l["A"].Id, PlaylistEdit.Move, ctx, toIndex: 3);
        down.Snapped.Should().Be("Écran pub H15");
        p.Move(l["A"].Id, down.Index).Should().BeTrue();
        p.Snapshot().Select(e => e.Title).Should().Equal("C", "Spot1", "Spot2", "Spot3", "A", "B");

        // Un spot se reordonne dans son propre ecran ; au bord de l'ecran, rien n'est recale.
        var inside = PlaylistEditRules.Evaluate(p.Snapshot(), l["Spot3"].Id, PlaylistEdit.Move, ctx, toIndex: 2);
        (inside.Allowed, inside.Index, inside.Snapped).Should().Be((true, 2, (string?)null));
        var edge = PlaylistEditRules.Evaluate(p.Snapshot(), l["B"].Id, PlaylistEdit.Move, ctx, toIndex: 1);
        (edge.Index, edge.Snapped).Should().Be((1, (string?)null));
    }

    [Fact]
    public void An_upward_snap_never_lands_before_what_has_already_played()
    {
        // L'ecran est commence : Spot1 joue. Remonter C dans l'ecran le place apres lui, pas avant la ligne a l'antenne.
        var (p, l) = Build(Line("Spot1", 30, EntryStatus.Playing, screen: "Écran"), Line("Spot2", 30, screen: "Écran"), Line("B", 180), Line("C", 180));
        var v = PlaylistEditRules.Evaluate(p.Snapshot(), l["C"].Id, PlaylistEdit.MakeNext, PlaylistEditContext.Idle(Now));
        (v.Allowed, v.Index, v.Snapped).Should().Be((true, 2, "Écran"));
        p.Move(l["C"].Id, v.Index);
        p.Snapshot().Select(e => e.Title).Should().Equal("Spot1", "Spot2", "C", "B");
    }


    /// <summary>Heures fixes tirees par le moteur (AUTO lance), rien a l'antenne.</summary>
    private static PlaylistEditContext Firing(DateTime now) => new(now, null, AutoChain: false, HardTimesFire: true);

    [Fact]
    public void Nothing_slips_in_just_before_an_imminent_hard_time()
    {
        var (p, l) = Build(Line("A", 180), Line("Top", 10, timing: EntryTiming.Hard, fixedAt: Now.AddSeconds(40)), Line("B", 180), Line("C", 180));
        PlaylistEditRules.Refusal(p.Snapshot(), l["C"].Id, PlaylistEdit.Move, Firing(Now), toIndex: 1)
            .Should().Be("L'heure fixe « Top » part dans moins de 45 secondes : plus rien ne peut se glisser juste avant elle.");
        PlaylistEditRules.Refusal(p.Snapshot(), l["C"].Id, PlaylistEdit.Move, Firing(Now), toIndex: 2).Should().BeNull("juste après l'heure fixe, c'est permis");
        PlaylistEditRules.Refusal(p.Snapshot(), l["C"].Id, PlaylistEdit.Move, Firing(Now.AddSeconds(-60)), toIndex: 1)
            .Should().BeNull("à 100 s de l'heure fixe, la place est encore libre");
        PlaylistEditRules.Refusal(p.Snapshot(), l["C"].Id, PlaylistEdit.Move, PlaylistEditContext.Idle(Now), toIndex: 1)
            .Should().BeNull("le moteur ne tire pas les heures fixes (LIVE, ou AUTO pas encore lancée)");
    }

    [Theory]
    [InlineData(false)] // LIVE, ou AUTO pas encore lancee : les heures fixes ne sont pas tirees
    [InlineData(true)]  // heures fixes tirees, mais celle-ci est depassee bien au-dela de sa duree : le moteur la saute
    public void A_hard_line_long_past_its_time_blocks_nothing(bool hardTimesFire)
    {
        // Flash de 14:00 encore en attente a 14:10.
        var (p, l) = Build(Line("Joue", 600, EntryStatus.Playing), Line("Flash", 60, timing: EntryTiming.Hard, fixedAt: Now.AddMinutes(-10)), Line("B", 180), Line("C", 180));
        var ctx = new PlaylistEditContext(Now, TimeSpan.FromSeconds(300), AutoChain: hardTimesFire, HardTimesFire: hardTimesFire);
        var list = p.Snapshot();
        PlaylistEditRules.Refusal(list, l["Flash"].Id, PlaylistEdit.Remove, ctx).Should().BeNull();
        PlaylistEditRules.Refusal(list, l["C"].Id, PlaylistEdit.Move, ctx, toIndex: 1).Should().BeNull("la ligne passe devant le flash dépassé");
        PlaylistEditRules.Refusal(list, l["C"].Id, PlaylistEdit.MakeNext, ctx).Should().BeNull();
        PlaylistEditRules.Refusal(list, l["B"].Id, PlaylistEdit.Remove, ctx).Should().BeNull();
    }

    [Fact]
    public void A_hard_line_just_due_stays_protected_while_the_engine_will_still_fire_it()
    {
        var (p, l) = Build(Line("Joue", 600, EntryStatus.Playing), Line("Flash", 60, timing: EntryTiming.Hard, fixedAt: Now.AddSeconds(-5)), Line("B", 180));
        var ctx = new PlaylistEditContext(Now, TimeSpan.FromSeconds(300), AutoChain: true, HardTimesFire: true);
        PlaylistEditRules.Refusal(p.Snapshot(), l["Flash"].Id, PlaylistEdit.Remove, ctx)
            .Should().Be("« Flash » part dans moins de 20 secondes : il ne peut plus être retiré.", "5 s de retard sur 60 s de durée : il part");
    }

    [Fact]
    public void A_command_line_takes_no_air_and_does_not_restart_the_estimate()
    {
        // A finit dans 60 s, B dure 180 s : X part dans 240 s. Une commande a heure fixe dans 10 s ne recale pas la suite, ne fait pas barriere.
        var cmd = PlaylistEntry.CommandEntry("Fade 1", "Commande");
        cmd.Timing = EntryTiming.Hard;
        cmd.FixedTimeUtc = Now.AddSeconds(10);
        var p = new Playlist();
        p.Append(Line("A", 300, EntryStatus.Playing));
        p.Append(Line("B", 180));
        var c = p.Append(cmd);
        var x = p.Append(Line("X", 180));
        var y = p.Append(Line("Y", 180));
        var ctx = new PlaylistEditContext(Now, TimeSpan.FromSeconds(60), AutoChain: true, HardTimesFire: true);
        PlaylistEditRules.Refusal(p.Snapshot(), x.Id, PlaylistEdit.Remove, ctx).Should().BeNull("X part dans 240 s, pas à l'heure de la commande");
        PlaylistEditRules.Refusal(p.Snapshot(), y.Id, PlaylistEdit.Move, ctx, toIndex: 2).Should().BeNull("glisser devant une commande à heure fixe est permis");
        PlaylistEditRules.Refusal(p.Snapshot(), c.Id, PlaylistEdit.Remove, ctx).Should().BeNull("une commande ne prend pas l'antenne");
    }

    [Fact]
    public void Skipping_the_next_follows_the_removal_guard()
    {
        var (p, l) = Build(Line("Joue", 180, EntryStatus.Playing), Line("Suivant", 180, EntryStatus.Loaded));
        PlaylistEditRules.Refusal(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.Skip, Auto(10))
            .Should().Be("« Suivant » part dans moins de 20 secondes : il ne peut plus être sauté.");
        PlaylistEditRules.Refusal(p.Snapshot(), l["Suivant"].Id, PlaylistEdit.Skip, Auto(30)).Should().BeNull();
        PlaylistEditRules.Apply(p, l["Suivant"].Id, PlaylistEdit.Skip, Auto(30)).Allowed.Should().BeTrue();
        p.Snapshot().Should().HaveCount(2, "Skip est seulement jugé : le saut passe par le moteur");
    }

    [Fact]
    public void Apply_judges_and_edits_under_the_playlist_lock()
    {
        var (p, l) = Build(Line("A", 180), Line("Spot1", 30, screen: "Écran"), Line("Spot2", 30, screen: "Écran"), Line("B", 180));
        int version = p.Version;
        var v = PlaylistEditRules.Apply(p, l["B"].Id, PlaylistEdit.Move, PlaylistEditContext.Idle(Now), toIndex: 2);
        (v.Allowed, v.Index, v.Snapped).Should().Be((true, 1, "Écran"));
        p.Snapshot().Select(e => e.Title).Should().Equal("A", "B", "Spot1", "Spot2");
        p.Version.Should().BeGreaterThan(version);
        PlaylistEditRules.Apply(p, 999, PlaylistEdit.Remove, PlaylistEditContext.Idle(Now)).Refusal.Should().Be(PlaylistEditRules.Gone);
        PlaylistEditRules.Apply(p, l["A"].Id, PlaylistEdit.Remove, PlaylistEditContext.Idle(Now)).Allowed.Should().BeTrue();
        p.Snapshot().Select(e => e.Title).Should().Equal("B", "Spot1", "Spot2");
    }

    // ------------------------------------------------------------------ vrai moteur, temps simule

    /// <summary>
    /// A (30 s) a l'antenne, B (5 s) arme derriere lui, C (5 s) ensuite. A <paramref name="atSeconds"/>, on demande le retrait de B par la meme
    /// voie que la telecommande (jugement et retrait sous le verrou). Accepte : B ne part jamais, C enchaine a 30 s. Refuse : B part a 30 s.
    /// Dans les deux cas, aucun silence.
    /// </summary>
    [Theory]
    [InlineData(5.0, true)]
    [InlineData(9.5, true)]    // 20,5 s avant l'enchainement
    [InlineData(10.5, false)]  // 19,5 s
    [InlineData(29.8, false)]  // 200 ms : engage
    [InlineData(29.98, false)] // 20 ms
    public void Removing_the_armed_next_is_refused_close_to_its_segue_and_never_leaves_a_silence_or_a_removed_title_on_air(double atSeconds, bool accepted)
    {
        using var sim = new OverlaySimulation();
        sim.Add(OverlaySimulation.Item("A", 30.0, level: 0.5f));
        var b = sim.Add(OverlaySimulation.Item("B", 5.0, level: 0.3f));
        var c = sim.Add(OverlaySimulation.Item("C", 5.0, level: 0.2f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(atSeconds));

        sim.Playlist.Snapshot().Single(e => e.Id == b.Id).Status.Should().Be(EntryStatus.Loaded, "B est préchargé");
        var verdict = PlaylistEditRules.Apply(sim.Playlist, b.Id, PlaylistEdit.Remove, sim.Engine.EditContext());
        verdict.Allowed.Should().Be(accepted, verdict.Refusal);
        if (atSeconds >= 29.8)
        {
            sim.Engine.IsCommitted(b.Id).Should().BeTrue("B est armé derrière A, à moins de 300 ms de l'enchaînement");
            verdict.Refusal.Should().Be("« B » est déjà en train de partir à l'antenne : il ne peut plus être retiré.");
        }
        else if (!accepted) verdict.Refusal.Should().Be("« B » part dans moins de 20 secondes : il ne peut plus être retiré.");

        sim.Run(TimeSpan.FromSeconds(33.0 - atSeconds));
        var expected = accepted ? c : b;
        var started = sim.Events.Single(e => e.Kind == EntryEventKind.Started && e.Entry.Id == expected.Id);
        (started.AtUtc - sim.T0).TotalSeconds.Should().BeApproximately(30.0, 0.03, "le suivant part à la fin de A");
        if (accepted) sim.Events.Should().NotContain(e => e.Entry.Id == b.Id && e.Kind == EntryEventKind.Started, "un titre retiré ne part jamais");
        int from = (int)(29.0 * OverlaySimulation.Fmt.SampleRate), to = (int)(32.5 * OverlaySimulation.Fmt.SampleRate);
        sim.Output.Skip(from).Take(to - from).Should().OnlyContain(x => x > 0.1f, "aucun silence à l'enchaînement");
        sim.At(30.5).Should().BeApproximately(accepted ? 0.2f : 0.3f, 1e-4f);
    }

    [Fact]
    public void In_auto_with_nothing_on_air_the_next_line_leaves_at_once_and_is_protected()
    {
        // AUTO lancee, la playlist s'est videe : une ligne ajoutee part au tour suivant.
        using var sim = new OverlaySimulation();
        sim.Add(OverlaySimulation.Item("A", 1.0));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(1.5));
        sim.Engine.Current.Should().BeNull();
        var b = sim.Add(OverlaySimulation.Item("B", 5.0, level: 0.3f));
        PlaylistEditRules.Refusal(sim.Playlist.Snapshot(), b.Id, PlaylistEdit.Remove, sim.Engine.EditContext())
            .Should().Be("« B » part dans moins de 20 secondes : il ne peut plus être retiré.");
    }

    [Fact]
    public void In_live_or_before_the_first_start_a_past_hard_line_blocks_nothing_on_the_real_engine()
    {
        using var live = new OverlaySimulation(PlayoutMode.Live);
        var flash = OverlaySimulation.Item("Flash", 60.0);
        flash.Timing = EntryTiming.Hard;
        flash.FixedTimeUtc = live.T0.AddMinutes(-10);
        var f1 = live.Add(flash);
        live.Run(TimeSpan.FromSeconds(1));
        PlaylistEditRules.Apply(live.Playlist, f1.Id, PlaylistEdit.Remove, live.Engine.EditContext()).Allowed.Should().BeTrue("en LIVE, le moteur ne tire pas les heures fixes");

        using var idle = new OverlaySimulation(PlayoutMode.Auto);
        var flash2 = OverlaySimulation.Item("Flash", 60.0);
        flash2.Timing = EntryTiming.Hard;
        flash2.FixedTimeUtc = idle.T0.AddMinutes(-10);
        var f2 = idle.Add(flash2);
        var other = idle.Add(OverlaySimulation.Item("B", 5.0));
        idle.Run(TimeSpan.FromSeconds(1));
        var ctx = idle.Engine.EditContext();
        PlaylistEditRules.Refusal(idle.Playlist.Snapshot(), other.Id, PlaylistEdit.MakeNext, ctx).Should().BeNull("AUTO pas encore lancée : rien ne part tout seul");
        PlaylistEditRules.Refusal(idle.Playlist.Snapshot(), f2.Id, PlaylistEdit.Remove, ctx).Should().BeNull();
    }

    [Fact]
    public void In_assist_the_next_line_is_neither_armed_nor_protected()
    {
        using var sim = new OverlaySimulation(PlayoutMode.Assist);
        sim.Add(OverlaySimulation.Item("A", 10.0));
        var b = sim.Add(OverlaySimulation.Item("B", 5.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(9.8));
        sim.Engine.IsCommitted(b.Id).Should().BeFalse();
        PlaylistEditRules.Refusal(sim.Playlist.Snapshot(), b.Id, PlaylistEdit.Remove, sim.Engine.EditContext()).Should().BeNull("en ASSIST, l'animateur lance le suivant lui-même");
    }

    [Fact]
    public void In_pause_nothing_chains_so_the_next_line_is_not_protected_by_the_estimate()
    {
        // Pause en ASSIST puis passage en AUTO : l'antenne reste en pause (REPRENDRE est verrouille en AUTO), rien n'enchaine.
        using var sim = new OverlaySimulation(PlayoutMode.Assist);
        sim.Add(OverlaySimulation.Item("A", 12.0));
        var b = sim.Add(OverlaySimulation.Item("B", 5.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(2));
        sim.Engine.Pause();
        sim.Run(TimeSpan.FromSeconds(0.1));
        sim.Engine.Mode = PlayoutMode.Auto;
        sim.Run(TimeSpan.FromSeconds(0.1));
        sim.Engine.IsPaused.Should().BeTrue();
        PlaylistEditRules.Refusal(sim.Playlist.Snapshot(), b.Id, PlaylistEdit.Remove, sim.Engine.EditContext()).Should().BeNull("en pause, B ne part pas tout seul");
    }

    // ------------------------------------------------------------------ insertion (complement ADR-0008 du 2026-11-15, gardes de l'insertion)

    private static PlaylistEntry NewLine(string title) => Line(title, 60);

    [Fact]
    public void An_insertion_in_front_of_a_committed_or_imminent_line_is_moved_just_after_it()
    {
        var (p, l) = Build(Line("Joue", 180, EntryStatus.Playing), Line("Suivant", 180, EntryStatus.Loaded), Line("Loin", 180));
        var committed = Auto(120, id => id == l["Suivant"].Id);
        var v = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 1, committed);
        (v.Allowed, v.Index).Should().Be((true, 2));
        v.Moved.Should().Be("placé après « Suivant », qui est déjà en train de partir à l'antenne");
        var soon = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 0, Auto(10));
        (soon.Index, soon.Moved).Should().Be((2, "placé après « Suivant », qui part dans moins de 20 secondes"), "l'index est d'abord ramené à la première ligne en attente");
        var free = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 1, Auto(120));
        (free.Index, free.Moved).Should().Be((1, (string?)null), "rien ne part dans les 20 s : l'index demandé est gardé");
        var far = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 3, Auto(10));
        (far.Index, far.Moved).Should().Be((3, (string?)null), "non-régression : une insertion lointaine ne bouge pas");
    }

    [Fact]
    public void An_insertion_into_the_middle_of_a_screen_goes_after_the_screen_but_its_start_stays_free()
    {
        // 0 A, 1 Spot1, 2 Spot2, 3 Spot3, 4 B
        var (p, _) = Build(Line("A", 180), Line("Spot1", 30, screen: "Écran pub H15"), Line("Spot2", 30, screen: "Écran pub H15"), Line("Spot3", 30, screen: "Écran pub H15"), Line("B", 180));
        var inside = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 2, PlaylistEditContext.Idle(Now));
        (inside.Index, inside.Snapped, inside.Moved).Should().Be((4, "Écran pub H15", "placé après l'écran « Écran pub H15 » : un écran ne se coupe pas"));
        var start = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 1, PlaylistEditContext.Idle(Now));
        (start.Index, start.Moved).Should().Be((1, (string?)null), "devant un écran pas commencé, l'index ne bouge pas");
        var inserted = PlaylistEditRules.ApplyInsert(p, NewLine("X"), 3, PlaylistEditContext.Idle(Now));
        inserted.Inserted.Id.Should().NotBe(0);
        p.Snapshot().Select(e => e.Title).Should().Equal("A", "Spot1", "Spot2", "Spot3", "X", "B");
    }

    [Fact]
    public void An_insertion_into_a_started_screen_goes_after_it()
    {
        var (p, _) = Build(Line("Spot1", 30, EntryStatus.Playing, screen: "Écran"), Line("Spot2", 30, screen: "Écran"), Line("B", 180));
        var v = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 1, PlaylistEditContext.Idle(Now));
        (v.Index, v.Snapped).Should().Be((2, "Écran"), "la musique ne tombe jamais entre deux spots");
    }

    [Fact]
    public void A_recycled_copy_goes_through_the_insertion_guards()
    {
        // Recycler = inserer une copie au premier rang a venir : jamais devant le suivant engage, jamais entre deux spots d'un ecran commence.
        var (p, l) = Build(Line("Ancien", 180, EntryStatus.Played), Line("Joue", 180, EntryStatus.Playing), Line("Suivant", 180, EntryStatus.Loaded), Line("Après", 180));
        var copy = p.RecycledCopyOf(l["Ancien"].Id)!;
        copy.Id.Should().Be(0, "la copie n'est pas encore insérée");
        p.Snapshot().Should().HaveCount(4);
        var (v, inserted) = PlaylistEditRules.ApplyInsert(p, copy, 0, Auto(120, id => id == l["Suivant"].Id));
        v.Moved.Should().Be("placé après « Suivant », qui est déjà en train de partir à l'antenne");
        p.Snapshot().Select(e => e.Title).Should().Equal("Ancien", "Joue", "Suivant", "Ancien", "Après");
        inserted.Note.Should().Be("recyclé");

        var (s, sl) = Build(Line("Ancien", 180, EntryStatus.Played), Line("Spot1", 30, EntryStatus.Playing, screen: "Écran"), Line("Spot2", 30, screen: "Écran"), Line("B", 180));
        var screen = PlaylistEditRules.ApplyInsert(s, s.RecycledCopyOf(sl["Ancien"].Id)!, 0, PlaylistEditContext.Idle(Now)).Verdict;
        screen.Moved.Should().Be("placé après l'écran « Écran » : un écran ne se coupe pas");
        s.Snapshot().Select(e => e.Title).Should().Equal("Ancien", "Spot1", "Spot2", "Ancien", "B");
        s.RecycledCopyOf(sl["Spot2"].Id).Should().BeNull("une ligne en attente ne se recycle pas");
    }

    [Fact]
    public void A_voice_track_is_refused_where_an_insertion_would_be_moved()
    {
        // Voix liee a sa voisine (complement ADR-0008 du 2026-11-16) : pas de recalage, un refus avec sa raison.
        var (p, l) = Build(Line("Passé", 180, EntryStatus.Played), Line("Joue", 180, EntryStatus.Playing), Line("B", 180), Line("C", 180),
            Line("Spot1", 30, screen: "Écran"), Line("Spot2", 30, screen: "Écran"), Line("D", 180));
        var list = p.Snapshot();
        int Index(string title) => list.ToList().FindIndex(e => e.Title == title);

        PlaylistEditRules.BoundInsertRefusal(list, Index("B"), Auto(19))
            .Should().Be("« B » part dans moins de 20 secondes : plus rien ne peut passer avant lui, le voice track n'est pas posé.");
        PlaylistEditRules.BoundInsertRefusal(list, Index("B"), Auto(120, id => id == l["B"].Id))
            .Should().Be("« B » est déjà en train de partir à l'antenne : plus rien ne peut passer avant lui, le voice track n'est pas posé.");
        PlaylistEditRules.BoundInsertRefusal(list, Index("B"), Auto(25)).Should().BeNull("B part dans plus de 20 s");
        PlaylistEditRules.BoundInsertRefusal(list, Index("C"), Auto(19)).Should().BeNull("apres la ligne qui part, la voix se pose");
        PlaylistEditRules.BoundInsertRefusal(list, Index("Spot2"), PlaylistEditContext.Idle(Now))
            .Should().Be("Le voice track tomberait au milieu de l'écran « Écran » : un écran ne se coupe pas.");
        PlaylistEditRules.BoundInsertRefusal(list, Index("Spot1"), PlaylistEditContext.Idle(Now)).Should().BeNull("devant l'ecran, il ne se coupe pas");
        PlaylistEditRules.BoundInsertRefusal(list, Index("Joue"), PlaylistEditContext.Idle(Now))
            .Should().Be("La ligne voisine est déjà passée : le voice track ne peut plus être posé là.");

        var (h, _) = Build(Line("Joue", 180, EntryStatus.Playing), Line("A", 180), Line("Top", 10, timing: EntryTiming.Hard, fixedAt: Now.AddSeconds(30)));
        PlaylistEditRules.BoundInsertRefusal(h.Snapshot(), 2, new PlaylistEditContext(Now, null, AutoChain: false, HardTimesFire: true))
            .Should().Be("L'heure fixe « Top » part dans moins de 45 secondes : plus rien ne peut se glisser juste avant elle.");
    }

    [Fact]
    public void An_insertion_just_before_an_imminent_fired_hard_time_goes_after_it()
    {
        var (p, _) = Build(Line("A", 180), Line("Top", 10, timing: EntryTiming.Hard, fixedAt: Now.AddSeconds(40)), Line("B", 180));
        var v = PlaylistEditRules.EvaluateInsert(p.Snapshot(), 1, Firing(Now));
        (v.Index, v.Moved).Should().Be((2, "placé après l'heure fixe « Top », qui part dans moins de 45 secondes"));
        PlaylistEditRules.EvaluateInsert(p.Snapshot(), 1, PlaylistEditContext.Idle(Now)).Index.Should().Be(1, "le moteur ne tire pas l'heure fixe");
        PlaylistEditRules.EvaluateInsert(p.Snapshot(), 1, Firing(Now.AddSeconds(-60))).Index.Should().Be(1, "à 100 s de l'heure fixe");
    }

    /// <summary>
    /// Vrai moteur : A (30 s) a l'antenne, B (5 s) arme derriere lui. Une insertion au premier rang a venir demandee a 200 ms de l'enchainement
    /// est recalee apres B : B part a 30 s, X apres lui, sans silence. Demandee a 5 s, elle reste devant B (B n'est pas encore protege).
    /// </summary>
    [Theory]
    [InlineData(29.8, true)]
    [InlineData(5.0, false)]
    public void An_insertion_never_jumps_ahead_of_the_armed_next_on_the_real_engine(double atSeconds, bool movedAfter)
    {
        using var sim = new OverlaySimulation();
        var a = sim.Add(OverlaySimulation.Item("A", 30.0, level: 0.5f));
        var b = sim.Add(OverlaySimulation.Item("B", 5.0, level: 0.3f));
        sim.Engine.PlayNext();
        sim.Run(TimeSpan.FromSeconds(atSeconds));
        int firstPending = sim.Playlist.With(list => list.FindIndex(e => e.IsPending));
        var (v, x) = PlaylistEditRules.ApplyInsert(sim.Playlist, OverlaySimulation.Item("X", 5.0, level: 0.2f), firstPending, sim.Engine.EditContext());
        v.Allowed.Should().BeTrue();
        if (movedAfter) v.Moved.Should().Be("placé après « B », qui est déjà en train de partir à l'antenne");
        else v.Moved.Should().BeNull();

        sim.Run(TimeSpan.FromSeconds(36.0 - atSeconds));
        var first = movedAfter ? b : x;
        var second = movedAfter ? x : b;
        double StartOf(PlaylistEntry e) => (sim.Events.Single(ev => ev.Kind == EntryEventKind.Started && ev.Entry.Id == e.Id).AtUtc - sim.T0).TotalSeconds;
        StartOf(first).Should().BeApproximately(30.0, 0.03);
        StartOf(second).Should().BeApproximately(35.0, 0.03);
        int from = (int)(29.0 * OverlaySimulation.Fmt.SampleRate), to = (int)(35.5 * OverlaySimulation.Fmt.SampleRate);
        sim.Output.Skip(from).Take(to - from).Should().OnlyContain(s => s > 0.1f, "aucun silence");
        _ = a;
    }
}
