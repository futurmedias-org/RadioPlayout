using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;
using Xunit;
using static Radio.Tests.Automation.VoiceTracking.VoiceTrackTestData;

namespace Radio.Tests.Automation.VoiceTracking;

public class VoiceTrackPlannerTests
{
    private static readonly VoiceTrackOptions Options = new();

    // Precedent : 3 min, segue a 2:57 ; suivant : intro de 12 s.
    private static readonly PlaylistEntry Previous = Entry(1, "Titre précédent", 180_000, 177_000);
    private static readonly PlaylistEntry Next = Entry(2, "Titre suivant", 200_000, 197_000, introEndMs: 12_000);

    [Fact]
    public void Nominal_talk_over_intro_cuts_previous_and_segues_when_next_starts()
    {
        // Voix commencee alors que le precedent etait a 2:50 ; 200 ms de silence avant la voix ; suivant lance a 4 s ; 400 ms de silence de fin.
        var rec = Recording(8000, leadingMs: 200, trailingMs: 400);
        var timeline = new VoiceTrackTimeline(170_000, 4000, 8000);

        var plan = VoiceTrackPlanner.Build(Previous, Next, rec, timeline, Options);

        var vt = plan.VoiceTrack;
        vt.Kind.Should().Be(ItemKind.Voicetrack);
        vt.Title.Should().Be("VT : Titre précédent -> Titre suivant");
        vt.Artist.Should().Be("Voice track");
        vt.FilePath.Should().Be(rec.FilePath);
        vt.DurationMs.Should().Be(8000);
        vt.Timing.Should().Be(EntryTiming.Normal);
        vt.FadeOutMs.Should().Be(0, "au segue le moteur fond l'element courant : un fondu couperait la voix sous l'intro de B");
        vt.Cues.FadeOutMs.Should().Be(0);
        vt.Cues.CueInMs.Should().Be(50);          // 200 - 150 de marge
        vt.Cues.CueOutMs.Should().Be(7850);       // 8000 - 400 + 250
        vt.Cues.SegueMs.Should().Be(4000);        // le suivant demarre a 4 s dans le VT
        vt.Status.Should().Be(EntryStatus.Queued);
        vt.Id.Should().Be(0);

        // Le precedent segue la ou la voix devient audible : 170 000 + 50, avec fondu de 2 s (coupe avant son cue-out - 500).
        plan.PreviousCues!.SegueMs.Should().Be(170_050);
        plan.PreviousCues!.FadeOutMs.Should().Be(2000);
        plan.PreviousCues!.CueInMs.Should().Be(Previous.Cues.CueInMs);
        plan.PreviousCues!.CueOutMs.Should().Be(Previous.Cues.CueOutMs);
        plan.PreviousCues!.GainDb.Should().Be(Previous.Cues.GainDb);
        plan.Timeline.Should().BeSameAs(timeline);
        plan.Warnings.Should().BeEmpty();
    }

    [Fact]
    public void Without_preview_previous_cues_are_unchanged()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(5000), new VoiceTrackTimeline(null, 2000, 5000), Options);
        plan.PreviousCues!.Should().BeSameAs(Previous.Cues);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(2000);
    }

    [Fact]
    public void Voice_started_after_the_previous_segue_leaves_previous_cues_unchanged()
    {
        // Position au debut de la voix = 178 000 > segue courant 177 000 : la voix a commence apres l'enchainement.
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(5000), new VoiceTrackTimeline(178_000, null, 5000), Options);
        plan.PreviousCues!.Should().BeSameAs(Previous.Cues);
    }

    [Fact]
    public void Next_not_started_means_segue_at_cue_out()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(6000, trailingMs: 1000), new VoiceTrackTimeline(null, null, 6000), Options);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(5250);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(5250);
        plan.Warnings.Should().BeEmpty();
    }

    [Fact]
    public void Silence_trimming_keeps_headroom_and_tail()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(10_000, leadingMs: 1000, trailingMs: 2000), new VoiceTrackTimeline(null, null, 10_000), Options);
        plan.VoiceTrack.Cues.CueInMs.Should().Be(850);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(8250);
        plan.VoiceTrack.AirLength.Should().Be(TimeSpan.FromMilliseconds(7400));
    }

    [Fact]
    public void Trimming_with_small_silences_never_goes_below_zero_or_above_duration()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(3000, leadingMs: 50, trailingMs: 100), new VoiceTrackTimeline(null, null, 3000), Options);
        plan.VoiceTrack.Cues.CueInMs.Should().Be(0);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(3000);
    }

    [Fact]
    public void Previous_fade_is_kept_when_voice_starts_just_before_its_cue_out()
    {
        // Precedent sans segue (enchaine au cue-out 180 000) ; voix a 179 800 : moins de 500 ms avant le cue-out, pas de fondu impose.
        var prev = Entry(1, "P", 180_000, null, fadeOutMs: 1234);
        var plan = VoiceTrackPlanner.Build(prev, Next, Recording(4000), new VoiceTrackTimeline(179_800, null, 4000), Options);
        plan.PreviousCues!.SegueMs.Should().Be(179_800);
        plan.PreviousCues!.FadeOutMs.Should().Be(1234);
    }

    [Fact]
    public void Previous_segue_never_moves_later_than_the_current_one()
    {
        // Position 176 900 + cueIn 850 = 177 750 > segue courant 177 000 : on garde 177 000.
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(10_000, leadingMs: 1000), new VoiceTrackTimeline(176_900, null, 10_000), Options);
        plan.PreviousCues!.SegueMs.Should().Be(177_000);
    }

    [Fact]
    public void Title_is_truncated_to_120_characters()
    {
        var longPrev = Entry(1, new string('a', 100), 60_000, null);
        var longNext = Entry(2, new string('b', 100), 60_000, null);
        var plan = VoiceTrackPlanner.Build(longPrev, longNext, Recording(2000), new VoiceTrackTimeline(null, null, 2000), Options);
        plan.VoiceTrack.Title.Should().HaveLength(120).And.StartWith("VT : aaaa");
    }

    [Fact]
    public void Warns_when_voice_track_is_long()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(50_000), new VoiceTrackTimeline(null, null, 50_000), Options);
        plan.Warnings.Should().ContainSingle(w => w.StartsWith("Voice track long"));
    }

    [Fact]
    public void Warns_when_next_is_started_less_than_300ms_after_the_voice()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(5000, leadingMs: 200), new VoiceTrackTimeline(null, 250, 5000), Options);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(250);
        plan.Warnings.Should().Contain(w => w.Contains("moins de 300 ms"));
    }

    [Fact]
    public void Warns_when_previous_is_cut_by_more_than_20_seconds()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(5000), new VoiceTrackTimeline(150_000, null, 5000), Options);
        plan.PreviousCues!.SegueMs.Should().Be(150_000);
        plan.Warnings.Should().ContainSingle(w => w.Contains("coupé de 27 s"));
    }

    [Fact]
    public void Warns_when_recording_is_almost_empty()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(2000, leadingMs: 1000, trailingMs: 1000), new VoiceTrackTimeline(null, null, 2000), Options);
        plan.VoiceTrack.Cues.CueInMs.Should().Be(850);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(1250);
        plan.Warnings.Should().ContainSingle(w => w.StartsWith("Prise presque vide"));
    }

    [Fact]
    public void Warns_about_long_leading_silence_but_trims_it_anyway()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(12_000, leadingMs: 6000), new VoiceTrackTimeline(null, null, 12_000), Options);
        plan.VoiceTrack.Cues.CueInMs.Should().Be(5850);
        plan.Warnings.Should().ContainSingle(w => w.StartsWith("Silence de tête"));
    }

    [Fact]
    public void Warns_when_voice_runs_past_the_intro_of_the_next()
    {
        // Suivant lance a 1 s, voix jusqu'a 20 s : 19 s de voix sur une intro de 12 s.
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(20_000), new VoiceTrackTimeline(null, 1000, 20_000), Options);
        plan.Warnings.Should().ContainSingle(w => w.Contains("dépasse la fin d'intro de « Titre suivant » de 7 s") && w.Contains("chant"));
    }

    [Fact]
    public void Silent_recording_keeps_the_whole_file_and_warns()
    {
        // Silences qui se recouvrent : rognage impossible, on garde tout, on avertit.
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(1000, leadingMs: 1000, trailingMs: 1000), new VoiceTrackTimeline(null, null, 1000), Options);
        plan.VoiceTrack.Cues.CueInMs.Should().Be(0);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(1000);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(1000);
        plan.Warnings.Should().Contain(w => w.StartsWith("Prise presque vide"));
    }

    [Fact]
    public void Extreme_data_is_clamped_without_exception()
    {
        var rec = Recording(-500, leadingMs: -100, trailingMs: int.MaxValue);
        var timeline = new VoiceTrackTimeline(int.MaxValue, int.MinValue, -500);
        var act = () => VoiceTrackPlanner.Build(Previous, Next, rec, timeline, new VoiceTrackOptions(PrerollMs: -1, HeadroomMs: -1, TailMs: -1, LongTrackWarningMs: 0, PreviousFadeOutMs: -1));
        var plan = act.Should().NotThrow().Subject;

        plan.VoiceTrack.DurationMs.Should().Be(0);
        plan.VoiceTrack.Cues.CueInMs.Should().Be(0);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(0);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(0);
        plan.PreviousCues!.Should().BeSameAs(Previous.Cues); // position au-dela du segue : inchange
        CueRules.Validate(plan.PreviousCues!, Previous.DurationMs).Should().BeEmpty();
        plan.Warnings.Should().NotBeEmpty();
    }

    [Fact]
    public void Next_offset_beyond_the_recording_is_clamped_to_cue_out()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(4000, trailingMs: 500), new VoiceTrackTimeline(null, 99_000, 4000), Options);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(3750);
        CueRules.Validate(plan.VoiceTrack.Cues, 4000).Should().BeEmpty();
    }

    [Fact]
    public void Produced_cues_are_valid_for_cue_rules()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(8000, leadingMs: 200, trailingMs: 400), new VoiceTrackTimeline(170_000, 4000, 8000), Options);
        CueRules.Validate(plan.VoiceTrack.Cues, plan.VoiceTrack.DurationMs).Should().BeEmpty();
        CueRules.Validate(plan.PreviousCues!, Previous.DurationMs).Should().BeEmpty();
    }

    [Fact]
    public void Title_truncation_never_splits_a_surrogate_pair()
    {
        // 5 ("VT : ") + 114 'a' = 119 caracteres, puis un emoji (2 unites UTF-16) : couper a 120 tomberait entre les deux moities.
        var prev = Entry(1, new string('a', 114) + "\U0001F600", 60_000, null);
        var next = Entry(2, new string('b', 50), 60_000, null);
        var plan = VoiceTrackPlanner.Build(prev, next, Recording(2000), new VoiceTrackTimeline(null, null, 2000), Options);
        plan.VoiceTrack.Title.Should().HaveLength(119);
        char.IsSurrogate(plan.VoiceTrack.Title[^1]).Should().BeFalse();
        // La serialisation JSON (DTO vers le serveur) doit accepter le titre.
        FluentActions.Invoking(() => System.Text.Json.JsonSerializer.Serialize(plan.VoiceTrack.Title)).Should().NotThrow();
    }

    [Fact]
    public void Voice_started_during_the_previous_intro_keeps_its_revised_cues_valid()
    {
        // Element court (sweeper 8 s, intro 5 s, segue 7 s) : la voix commence a 2 s, pendant l'intro. La fin d'intro
        // ne peut pas rester apres le nouveau segue (CueRules), elle est ramenee au segue.
        var prev = Entry(1, "Sweeper", 8000, 7000, introEndMs: 5000);
        var plan = VoiceTrackPlanner.Build(prev, Next, Recording(4000), new VoiceTrackTimeline(2000, null, 4000), Options);
        plan.PreviousCues!.SegueMs.Should().Be(2000);
        plan.PreviousCues!.IntroEndMs.Should().Be(2000);
        CueRules.Validate(plan.PreviousCues!, prev.DurationMs).Should().BeEmpty();

        // Voix apres la fin d'intro : la fin d'intro n'est pas touchee.
        var later = VoiceTrackPlanner.Build(prev, Next, Recording(4000), new VoiceTrackTimeline(6000, null, 4000), Options);
        later.PreviousCues!.IntroEndMs.Should().Be(5000);
    }

    // ------------------------------------------------------------------ un seul element (2026-09-23 : « caler la voix sur un ou deux elements »)

    [Fact]
    public void Without_previous_the_voice_is_placed_before_the_next_and_nothing_is_revised()
    {
        // Voix « avant B » : la prise demarre seule, B est lance a 3 s ; aucun precedent a retoucher.
        var plan = VoiceTrackPlanner.Build(null, Next, Recording(6000, leadingMs: 200, trailingMs: 300), new VoiceTrackTimeline(null, 3000, 6000), Options);
        plan.HasPrevious.Should().BeFalse();
        plan.PreviousCues!.Should().BeNull();
        plan.VoiceTrack.Title.Should().Be("VT : avant Titre suivant");
        plan.VoiceTrack.Cues.CueInMs.Should().Be(50);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(5950);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(3000);
        plan.Warnings.Should().BeEmpty();
        CueRules.Validate(plan.VoiceTrack.Cues, 6000).Should().BeEmpty();
    }

    [Fact]
    public void Without_next_the_voice_covers_the_end_of_the_previous_and_segues_at_its_own_end()
    {
        // Voix « apres A » : la voix commence quand A est a 2:50, personne n'est lance ; le VT enchaine a sa fin (segue = cue-out).
        var plan = VoiceTrackPlanner.Build(Previous, null, Recording(8000, trailingMs: 400), new VoiceTrackTimeline(170_000, null, 8000), Options);
        plan.HasPrevious.Should().BeTrue();
        plan.VoiceTrack.Title.Should().Be("VT : après Titre précédent");
        plan.VoiceTrack.Cues.SegueMs.Should().Be(7850);
        plan.PreviousCues!.SegueMs.Should().Be(170_000);
        plan.PreviousCues!.FadeOutMs.Should().Be(2000);
        plan.Warnings.Should().BeEmpty();

        // Un offset de suivant sans suivant (impossible depuis la session) est ignore, pas d'exception.
        var stray = VoiceTrackPlanner.Build(Previous, null, Recording(8000), new VoiceTrackTimeline(170_000, 2000, 8000), Options);
        stray.VoiceTrack.Cues.SegueMs.Should().Be(8000);
    }

    [Fact]
    public void Without_any_element_the_planner_refuses()
    {
        var act = () => VoiceTrackPlanner.Build(null, null, Recording(2000), new VoiceTrackTimeline(null, null, 2000), Options);
        act.Should().Throw<ArgumentException>();
    }

    // ------------------------------------------------------------------ recalage apres coup (poignees de la fenetre)

    [Fact]
    public void Revise_moves_the_next_start_and_the_previous_segue_and_refreshes_only_the_placement_warnings()
    {
        var rec = Recording(50_000, leadingMs: 200, trailingMs: 400);
        var plan = VoiceTrackPlanner.Build(Previous, Next, rec, new VoiceTrackTimeline(150_000, 250, 50_000), Options);
        plan.Warnings.Should().HaveCount(4, "long, lance trop tot, depasse l'intro, precedent coupe");

        // B recule a 6 s dans la prise (plus d'alerte « trop tot »), A coupe de 5 s seulement (plus d'alerte de coupe) ; « long » reste.
        var revised = VoiceTrackPlanner.Revise(plan, Previous, Next, new VoiceTrackTimeline(172_000, 6000, 50_000), Options);
        revised.VoiceTrack.Cues.SegueMs.Should().Be(6000);
        revised.VoiceTrack.Cues.CueInMs.Should().Be(50, "le rognage n'est pas refait");
        revised.VoiceTrack.Cues.CueOutMs.Should().Be(49_850);
        revised.VoiceTrack.FilePath.Should().Be(rec.FilePath);
        revised.VoiceTrack.Title.Should().Be(plan.VoiceTrack.Title);
        revised.PreviousCues!.SegueMs.Should().Be(172_050);
        revised.PreviousCues.FadeOutMs.Should().Be(2000);
        revised.Timeline.Should().Be(new VoiceTrackTimeline(172_000, 6000, 50_000));
        revised.Warnings.Should().HaveCount(2).And.Contain(w => w.StartsWith("Voice track long")).And.Contain(w => w.Contains("dépasse la fin d'intro"));
        CueRules.Validate(revised.VoiceTrack.Cues, 50_000).Should().BeEmpty();
        CueRules.Validate(revised.PreviousCues, Previous.DurationMs).Should().BeEmpty();

        // Les avertissements etrangers au placement (session de demonstration, etc.) sont conserves tels quels.
        var custom = plan with { Warnings = new List<string>(plan.Warnings) { "Session de démonstration." } };
        VoiceTrackPlanner.Revise(custom, Previous, Next, new VoiceTrackTimeline(172_000, 6000, 50_000), Options).Warnings.Should().Contain("Session de démonstration.");
    }

    [Fact]
    public void Revise_clamps_like_build_and_exposes_the_ranges()
    {
        var plan = VoiceTrackPlanner.Build(Previous, Next, Recording(8000, leadingMs: 200, trailingMs: 400), new VoiceTrackTimeline(170_000, 4000, 8000), Options);
        VoiceTrackPlanner.NextStartRange(plan).Should().Be((50, 7850));
        VoiceTrackPlanner.PreviousPositionRange(plan, Previous).Should().Be((-50, 176_950), "cue-in 0 et segue 177 000, moins le rognage de tete de 50 ms");
        VoiceTrackPlanner.PreviousPositionRange(plan, null).Should().BeNull();

        var tooLate = VoiceTrackPlanner.Revise(plan, Previous, Next, new VoiceTrackTimeline(176_990, 9999, 8000), Options);
        tooLate.VoiceTrack.Cues.SegueMs.Should().Be(7850, "B ne part jamais apres la fin de la voix");
        tooLate.PreviousCues!.SegueMs.Should().Be(177_000, "l'enchainement de A ne recule jamais apres l'original");
        var tooEarly = VoiceTrackPlanner.Revise(plan, Previous, Next, new VoiceTrackTimeline(-500, -100, 8000), Options);
        tooEarly.VoiceTrack.Cues.SegueMs.Should().Be(50, "B ne part jamais avant le debut de la voix");
        tooEarly.PreviousCues!.SegueMs.Should().Be(0, "jamais avant le cue-in de A");
        var keepId = VoiceTrackPlanner.Revise(plan with { VoiceTrack = plan.VoiceTrack.Clone() }, Previous, Next, plan.Timeline, Options);
        keepId.VoiceTrack.Cues.Should().Be(plan.VoiceTrack.Cues);
    }
}
