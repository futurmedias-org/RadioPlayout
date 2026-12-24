using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

public class BacktimingTests
{
    private static readonly DateTime Now = new(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);

    private static PlaylistEntry Entry(long id, int seconds, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null, int segueBeforeEndSec = 3, EntryStatus status = EntryStatus.Queued)
        => new()
        {
            Id = id,
            Title = "T" + id,
            Artist = "A",
            DurationMs = seconds * 1000,
            Cues = new CuePointsDto(0, seconds * 1000, null, null, (seconds - segueBeforeEndSec) * 1000, null, null, 0),
            Timing = timing,
            FixedTimeUtc = fixedAt,
            Status = status,
        };

    [Fact]
    public void Floating_entries_chain_from_now_using_segue_points()
    {
        var list = new List<PlaylistEntry> { Entry(1, 180), Entry(2, 200), Entry(3, 60) };
        var r = Backtiming.Compute(list, Now, null);
        list[0].ScheduledAtUtc.Should().Be(Now);
        list[1].ScheduledAtUtc.Should().Be(Now.AddSeconds(177));
        list[2].ScheduledAtUtc.Should().Be(Now.AddSeconds(177 + 197));
        r.EndOfPlaylistUtc.Should().Be(Now.AddSeconds(177 + 197 + 57));
        r.Conflicts.Should().BeEmpty();
    }

    [Fact]
    public void Chain_starts_after_the_remaining_time_of_the_playing_entry_and_reports_offset()
    {
        var playing = Entry(1, 180, status: EntryStatus.Playing);
        playing.ScheduledAtUtc = Now.AddSeconds(-100);
        playing.StartedAtUtc = Now.AddSeconds(-88); // demarre 12 s en retard
        var list = new List<PlaylistEntry> { playing, Entry(2, 200) };
        var r = Backtiming.Compute(list, Now, TimeSpan.FromSeconds(89));
        list[1].ScheduledAtUtc.Should().Be(Now.AddSeconds(89));
        r.OffsetFromSchedule.Should().Be(TimeSpan.FromSeconds(12));
    }

    [Fact]
    public void Hard_time_in_the_future_pins_the_entry_and_reports_the_gap_without_pulling_items_from_after_it()
    {
        var hardAt = Now.AddSeconds(200);
        var list = new List<PlaylistEntry> { Entry(1, 60), Entry(2, 30, EntryTiming.Hard, hardAt), Entry(3, 60), Entry(4, 400) };
        var r = Backtiming.Compute(list, Now, null);
        // Trou de 143 s avant l'heure fixe : il reste un trou (comble a l'antenne par un bouche-trou), l'element 3 qui la suit n'est
        // plus avance devant elle (complement ADR-0011 du 2026-09-27 : rien de ce qui suit une heure fixe ne passe avant elle).
        list.Select(e => e.Id).Should().Equal(1, 2, 3, 4);
        list[0].ScheduledAtUtc.Should().Be(Now);
        list[1].ScheduledAtUtc.Should().Be(hardAt);
        list[2].ScheduledAtUtc.Should().Be(hardAt.AddSeconds(27));
        r.Conflicts.Should().ContainSingle(c => c.Kind == ConflictKind.Gap && c.EntryId == 2).Which.Amount.Should().Be(TimeSpan.FromSeconds(200 - 57));
        r.Conflicts.Should().HaveCount(1);
    }

    [Fact]
    public void Small_overrun_on_a_hard_time_is_reported_as_truncation_of_the_previous_entry()
    {
        var hardAt = Now.AddSeconds(170); // l'element 1 (177 s d'antenne) deborde de 7 s : moins de 50 %, on coupe
        var list = new List<PlaylistEntry> { Entry(1, 180), Entry(2, 30, EntryTiming.Hard, hardAt) };
        var r = Backtiming.Compute(list, Now, null);
        list[0].ScheduledAtUtc.Should().Be(Now);
        list[1].ScheduledAtUtc.Should().Be(hardAt);
        r.Conflicts.Should().ContainSingle(c => c.Kind == ConflictKind.Truncation && c.EntryId == 1).Which.Amount.Should().Be(TimeSpan.FromSeconds(7));
    }

    [Fact]
    public void Entries_that_cannot_start_before_a_hard_time_are_announced_never_moved()
    {
        var hardAt = Now.AddSeconds(100);
        // 1 (97 s) part avant l'heure fixe et deborde de 0 s ; 2 (177 s) demarrerait a +97 s et 5 (inseree a la main) a +274 s :
        // 2 est coupe apres 3 s ; 5 ne demarrera pas avant l'heure fixe, elle passera juste apres. Rien ne bouge dans la liste.
        var manual = Entry(5, 60);
        manual.Origin = EntryOrigin.Manual;
        var late = Entry(6, 60);
        var list = new List<PlaylistEntry> { Entry(1, 100), Entry(2, 180), manual, late, Entry(3, 30, EntryTiming.Hard, hardAt), Entry(4, 60) };
        var r = Backtiming.Compute(list, Now, null, new BacktimingOptions(TimeZone: TimeZoneInfo.CreateCustomTimeZone("UTC+2", TimeSpan.FromHours(2), "UTC+2", "UTC+2")));
        list.Select(e => e.Id).Should().Equal(1, 2, 5, 6, 3, 4);
        list[4].ScheduledAtUtc.Should().Be(hardAt);
        list[5].ScheduledAtUtc.Should().Be(hardAt.AddSeconds(27));
        r.Conflicts.Should().ContainSingle(c => c.Kind == ConflictKind.Truncation).Which.EntryId.Should().Be(2);
        r.Conflicts.Single(c => c.Kind == ConflictKind.Truncation).Amount.Should().Be(TimeSpan.FromSeconds(97 + 177 - 100));
        r.Conflicts.Where(c => c.Kind == ConflictKind.Overflow).Select(c => c.EntryId).Should().Equal(5, 6);
        r.Conflicts.Single(c => c.EntryId == 5).Message.Should().Contain("inséré à la main").And.Contain("12:01:40", "heure locale de la station (UTC+2)");
        r.Conflicts.Single(c => c.EntryId == 6).Message.Should().Contain("sauté");
        r.Conflicts.Should().NotContain(c => c.Kind == ConflictKind.Gap);
    }

    [Fact]
    public void Soft_time_waits_for_the_previous_entry_and_never_starts_early()
    {
        var soft = Now.AddSeconds(300);
        var late = new List<PlaylistEntry> { Entry(1, 400), Entry(2, 30, EntryTiming.Soft, soft) };
        Backtiming.Compute(late, Now, null);
        late[1].ScheduledAtUtc.Should().Be(Now.AddSeconds(397), "l'heure souple attend la fin de l'element en cours");

        var early = new List<PlaylistEntry> { Entry(1, 60), Entry(2, 30, EntryTiming.Soft, soft) };
        var r = Backtiming.Compute(early, Now, null);
        early[1].ScheduledAtUtc.Should().Be(soft, "jamais avant l'heure");
        r.Conflicts.Should().ContainSingle(c => c.Kind == ConflictKind.Gap);
    }

    [Fact]
    public void Done_entries_are_ignored_and_never_moved()
    {
        var hardAt = Now.AddSeconds(10);
        var list = new List<PlaylistEntry> { Entry(1, 100, status: EntryStatus.Played), Entry(2, 100, status: EntryStatus.Playing), Entry(3, 30, EntryTiming.Hard, hardAt) };
        list[1].ScheduledAtUtc = Now.AddSeconds(-50); list[1].StartedAtUtc = Now.AddSeconds(-50);
        var r = Backtiming.Compute(list, Now, TimeSpan.FromSeconds(47));
        list.Select(e => e.Id).Should().Equal(1, 2, 3);
        list[0].ScheduledAtUtc.Should().BeNull();
        r.Conflicts.Should().ContainSingle(c => c.Kind == ConflictKind.Truncation && c.EntryId == 2);
    }

    [Fact]
    public void Playlist_edits_keep_pending_order_rules()
    {
        var pl = new Playlist();
        var a = pl.Append(Entry(0, 10));
        var b = pl.Append(Entry(0, 10));
        var c = pl.Append(Entry(0, 10));
        a.Id.Should().BeLessThan(b.Id);
        pl.MakeNext(c.Id).Should().BeTrue();
        pl.Snapshot().Select(e => e.Id).Should().Equal(c.Id, a.Id, b.Id);
        pl.With(list => { list[0].Status = EntryStatus.Playing; return 0; });
        pl.Move(b.Id, 0).Should().BeTrue();
        pl.Snapshot().Select(e => e.Id).Should().Equal(c.Id, b.Id, a.Id);
        pl.Remove(c.Id).Should().BeFalse("l'element en cours ne se retire pas");
        pl.Remove(a.Id).Should().BeTrue();
        pl.Version.Should().BeGreaterThan(3);
    }

    [Fact]
    public void Move_is_bounded_to_the_pending_zone_and_lands_at_the_requested_index()
    {
        var pl = new Playlist();
        var played = pl.Append(Entry(0, 10, status: EntryStatus.Played));
        var onAir = pl.Append(Entry(0, 10, status: EntryStatus.Playing));
        var a = pl.Append(Entry(0, 10));
        var b = pl.Append(Entry(0, 10));
        var c = pl.Append(Entry(0, 10));
        var d = pl.Append(Entry(0, 10));
        pl.Move(played.Id, 4).Should().BeFalse("une ligne passee ne bouge plus");
        pl.Move(onAir.Id, 4).Should().BeFalse("la ligne a l'antenne ne bouge pas");
        pl.Move(d.Id, 0).Should().BeTrue("borne au premier en attente");
        pl.Snapshot().Select(e => e.Id).Should().Equal(played.Id, onAir.Id, d.Id, a.Id, b.Id, c.Id);
        pl.Move(d.Id, 4).Should().BeTrue("vers le bas : l'index final est celui demande");
        pl.Snapshot().Select(e => e.Id).Should().Equal(played.Id, onAir.Id, a.Id, b.Id, d.Id, c.Id);
        pl.Move(a.Id, 99).Should().BeTrue("au-dela de la fin : derniere position");
        pl.Snapshot().Select(e => e.Id).Should().Equal(played.Id, onAir.Id, b.Id, d.Id, c.Id, a.Id);
        pl.Move(12345, 2).Should().BeFalse("inconnu");
    }
}
