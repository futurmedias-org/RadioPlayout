using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;
using Xunit;
using static Radio.Tests.Automation.VoiceTracking.VoiceTrackTestData;

namespace Radio.Tests.Automation.VoiceTracking;

public class PlaylistVoiceTrackExtensionsTests
{
    private static Playlist Build(EntryStatus previousStatus = EntryStatus.Queued)
    {
        var p = new Playlist();
        p.AppendRange(new[]
        {
            Entry(0, "A", 180_000, 177_000, status: EntryStatus.Played),
            Entry(0, "B", 180_000, 177_000, status: previousStatus),
            Entry(0, "C", 200_000, 197_000, introEndMs: 12_000),
            Entry(0, "D", 120_000, 118_000),
        });
        return p;
    }

    private static VoiceTrackPlanResult PlanFor(Playlist p)
    {
        var entries = p.Snapshot();
        var previous = entries[1];
        var next = entries[2];
        return VoiceTrackPlanner.Build(previous, next, Recording(8000, leadingMs: 200, trailingMs: 400), new VoiceTrackTimeline(170_000, 4000, 8000), new VoiceTrackOptions());
    }

    [Fact]
    public void Inserts_the_voice_track_right_after_the_previous_and_revises_its_cues()
    {
        var p = Build();
        var plan = PlanFor(p);
        long previousId = p.Snapshot()[1].Id;
        int changed = 0;
        p.Changed += () => changed++;
        int version = p.Version;

        var vt = p.InsertVoiceTrack(previousId, plan);

        vt.Id.Should().BeGreaterThan(0);
        vt.Kind.Should().Be(ItemKind.Voicetrack);
        vt.Status.Should().Be(EntryStatus.Queued);
        vt.Note.Should().BeNull();
        changed.Should().Be(1);
        p.Version.Should().Be(version + 1);

        var list = p.Snapshot();
        list.Select(e => e.Title).Should().Equal("A", "B", vt.Title, "C", "D");
        list[2].Id.Should().Be(vt.Id);
        list[2].Cues.Should().Be(plan.VoiceTrack.Cues);
        list[2].FadeOutMs.Should().Be(0, "le VT ne fond jamais : la voix continue sous l'intro du suivant");

        var previous = list[1];
        previous.Id.Should().Be(previousId);
        previous.Cues.Should().Be(plan.PreviousCues);
        previous.Cues.SegueMs.Should().Be(170_050);
        previous.FadeOutMs.Should().Be(2000);
        previous.NextStartMs.Should().Be(170_050);
        // Tout le reste du precedent est conserve.
        previous.Title.Should().Be("B");
        previous.MediaItemId.Should().Be(100);
        previous.Status.Should().Be(EntryStatus.Queued);
        previous.DurationMs.Should().Be(180_000);
        previous.FilePath.Should().Be("C:\\media\\0.flac");
    }

    [Theory]
    [InlineData(EntryStatus.Playing)]
    [InlineData(EntryStatus.Played)]
    public void Previous_not_pending_is_left_untouched_but_the_voice_track_is_still_inserted(EntryStatus status)
    {
        var p = Build(status);
        var plan = PlanFor(p);
        var before = p.Snapshot()[1];

        var vt = p.InsertVoiceTrack(before.Id, plan);

        var list = p.Snapshot();
        list.Select(e => e.Title).Should().Equal("A", "B", vt.Title, "C", "D");
        list[1].Cues.Should().Be(before.Cues);
        list[1].FadeOutMs.Should().Be(before.FadeOutMs);
        list[1].Status.Should().Be(status);
        vt.Note.Should().NotBeNullOrEmpty();
        list[2].Note.Should().Be(vt.Note);
    }

    [Fact]
    public void Loaded_previous_keeps_its_instance_and_cues_because_a_player_slot_references_it()
    {
        // Un element Loaded est reference par un slot de l'AutomationEngine (PlayerItem deja charge, statut ecrit sur cette
        // instance) : le remplacer par une copie ferait diverger playlist et slot (la copie resterait Loaded apres diffusion
        // et serait rejouee). On garde l'instance, marqueurs intacts, et on le dit sur le VT.
        var p = Build(EntryStatus.Loaded);
        var scheduled = new DateTime(2026, 9, 21, 12, 0, 0, DateTimeKind.Utc);
        p.Mutate(list => { list[1].ScheduledAtUtc = scheduled; list[1].Note = "note"; });
        var plan = PlanFor(p);
        var instance = p.With(list => list[1]);

        var vt = p.InsertVoiceTrack(instance.Id, plan);

        p.With(list => list[1]).Should().BeSameAs(instance);
        var previous = p.Snapshot()[1];
        previous.Status.Should().Be(EntryStatus.Loaded);
        previous.ScheduledAtUtc.Should().Be(scheduled);
        previous.Note.Should().Be("note");
        previous.Cues.SegueMs.Should().Be(177_000);
        previous.FadeOutMs.Should().Be(3000);
        p.Snapshot()[2].Id.Should().Be(vt.Id);
        vt.Note.Should().Contain("déjà chargé");
    }

    [Fact]
    public void Queued_previous_is_replaced_by_a_copy_with_the_same_id()
    {
        var p = Build();
        var plan = PlanFor(p);
        var instance = p.With(list => list[1]);

        p.InsertVoiceTrack(instance.Id, plan);

        var replaced = p.With(list => list[1]);
        replaced.Should().NotBeSameAs(instance);
        replaced.Id.Should().Be(instance.Id);
        replaced.Cues.SegueMs.Should().Be(170_050);
    }

    [Fact]
    public void Keeps_a_preassigned_voice_track_id()
    {
        var p = Build();
        var plan = PlanFor(p);
        var withId = new PlaylistEntry
        {
            Id = 4242,
            Kind = plan.VoiceTrack.Kind,
            Title = plan.VoiceTrack.Title,
            Artist = plan.VoiceTrack.Artist,
            FilePath = plan.VoiceTrack.FilePath,
            DurationMs = plan.VoiceTrack.DurationMs,
            Cues = plan.VoiceTrack.Cues,
            FadeOutMs = plan.VoiceTrack.FadeOutMs,
        };
        var vt = p.InsertVoiceTrack(p.Snapshot()[1].Id, plan with { VoiceTrack = withId });
        vt.Id.Should().Be(4242);
        p.Snapshot()[2].Id.Should().Be(4242);
    }

    [Fact]
    public void Unknown_previous_throws_and_leaves_the_playlist_unchanged()
    {
        var p = Build();
        var plan = PlanFor(p);
        var before = p.Snapshot().Select(e => e.Id).ToList();
        p.Invoking(x => x.InsertVoiceTrack(9999, plan)).Should().Throw<InvalidOperationException>();
        p.Snapshot().Select(e => e.Id).Should().Equal(before);
    }

    // ------------------------------------------------------------------ voix sur un seul element (2026-09-23)

    private static VoiceTrackPlanResult PlanBefore(Playlist p)
        => VoiceTrackPlanner.Build(null, p.Snapshot()[2], Recording(6000, leadingMs: 200, trailingMs: 300), new VoiceTrackTimeline(null, 3000, 6000), new VoiceTrackOptions());

    [Fact]
    public void A_plan_without_previous_anchored_after_any_line_leaves_that_line_untouched_and_adds_no_note()
    {
        // Voix « avant C » ancree sur B (l'element qui precede C), B deja a l'antenne : B n'est pas retouche, pas de note « déjà lancé ».
        var p = Build(EntryStatus.Playing);
        var plan = PlanBefore(p);
        var anchor = p.Snapshot()[1];

        var vt = p.InsertVoiceTrack(anchor.Id, plan);

        var list = p.Snapshot();
        list.Select(e => e.Title).Should().Equal("A", "B", vt.Title, "C", "D");
        list[1].Cues.Should().Be(anchor.Cues);
        list[1].Status.Should().Be(EntryStatus.Playing);
        vt.Note.Should().BeNull();
        vt.Title.Should().Be("VT : avant C");
        list[2].Cues.SegueMs.Should().Be(3000);
    }

    [Fact]
    public void Inserts_before_the_next_when_there_is_no_previous()
    {
        var p = Build();
        var plan = PlanBefore(p);
        long nextId = p.Snapshot()[2].Id;
        int changed = 0;
        p.Changed += () => changed++;

        var vt = p.InsertVoiceTrackBefore(nextId, plan);

        changed.Should().Be(1);
        var list = p.Snapshot();
        list.Select(e => e.Title).Should().Equal("A", "B", vt.Title, "C", "D");
        list[3].Id.Should().Be(nextId);
        list[3].Cues.SegueMs.Should().Be(197_000, "le suivant garde ses marqueurs : c'est le segue du VT qui le lance sous la voix");
        vt.Status.Should().Be(EntryStatus.Queued);
    }

    [Theory]
    [InlineData(EntryStatus.Loaded)]
    [InlineData(EntryStatus.Playing)]
    public void Cannot_insert_before_a_next_that_a_player_already_holds(EntryStatus status)
    {
        var p = Build();
        p.Mutate(list => list[2].Status = status);
        var plan = PlanBefore(p);
        var before = p.Snapshot().Select(e => e.Id).ToList();
        p.Invoking(x => x.InsertVoiceTrackBefore(before[2], plan)).Should().Throw<InvalidOperationException>().WithMessage("*C*ne peut plus passer avant lui*");
        p.Snapshot().Select(e => e.Id).Should().Equal(before);
        p.Invoking(x => x.InsertVoiceTrackBefore(9999, plan)).Should().Throw<InvalidOperationException>();
    }
}
