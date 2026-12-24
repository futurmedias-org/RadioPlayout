using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Insertion d'une heure de log a sa place dans la playlist (complement ADR-0011 du 2026-09-27), sans audio.</summary>
public sealed class PlaylistInsertHourTests
{
    private static readonly DateTime H = new(2026, 9, 25, 19, 0, 0, DateTimeKind.Utc);

    private static PlaylistEntry Line(string title, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null, DateTime? scheduled = null, EntryOrigin origin = EntryOrigin.Other, EntryStatus status = EntryStatus.Queued)
        => new()
        {
            Title = title,
            Artist = "",
            FilePath = "const:0.5:48000",
            DurationMs = 60_000,
            Cues = new CuePointsDto(0, 60_000, null, null, 57_000, null, null, 0),
            Timing = timing,
            FixedTimeUtc = fixedAt,
            ScheduledAtUtc = scheduled,
            Origin = origin,
            Status = status,
        };

    private static List<PlaylistEntry> HourLines(DateTime h, int n)
        => new[] { Line($"top {h:HH}", EntryTiming.Hard, h, h) }.Concat(Enumerable.Range(1, n - 1).Select(i => Line($"{h:HH} ligne {i}", scheduled: h.AddMinutes(i * 4)))).ToList();

    private static List<string> Titles(Playlist p) => p.Snapshot().Select(e => e.Title).ToList();

    [Fact]
    public void The_hour_goes_right_after_the_previous_hour_and_before_a_later_one_already_there()
    {
        var p = new Playlist();
        p.Append(Line("18 jouee", status: EntryStatus.Played));
        p.InsertHour(H.AddHours(-1), HourLines(H.AddHours(-1), 3));
        p.InsertHour(H.AddHours(1), HourLines(H.AddHours(1), 2)); // chargee en avance (bouton « Charger l'heure suivante » deux fois)
        var added = p.InsertHour(H, HourLines(H, 3));
        added.Should().HaveCount(3);
        added.Should().OnlyContain(e => e.LogHourUtc == H && e.Origin == EntryOrigin.Log && e.Id > 0);
        Titles(p).Should().Equal("18 jouee", "top 18", "18 ligne 1", "18 ligne 2", "top 19", "19 ligne 1", "19 ligne 2", "top 20", "20 ligne 1");
    }

    [Fact]
    public void Loading_the_same_hour_twice_changes_nothing()
    {
        var p = new Playlist();
        p.InsertHour(H, HourLines(H, 3)).Should().HaveCount(3);
        int version = p.Version;
        p.InsertHour(H, HourLines(H, 3)).Should().BeEmpty("heure deja presente : pas de doublon");
        p.Version.Should().Be(version);
        // Meme quand ses lignes sont deja jouees ou sautees
        p.With(list => { foreach (var e in list) e.Status = EntryStatus.Played; return 0; });
        p.InsertHour(H, HourLines(H, 3)).Should().BeEmpty();
        p.Snapshot().Should().HaveCount(3);
    }

    [Fact]
    public void Lines_without_planned_time_already_waiting_stay_in_front_of_the_new_hour()
    {
        var p = new Playlist();
        p.InsertHour(H.AddHours(-1), HourLines(H.AddHours(-1), 2));
        p.Append(Line("inséré par l'animateur", origin: EntryOrigin.Manual));
        p.Append(Line("secours"));
        p.InsertHour(H, HourLines(H, 2));
        Titles(p).Should().Equal("top 18", "18 ligne 1", "inséré par l'animateur", "secours", "top 19", "19 ligne 1");
    }

    [Fact]
    public void A_fixed_time_line_inserted_early_inside_the_hour_is_placed_among_its_lines_by_time()
    {
        var p = new Playlist();
        p.InsertHour(H.AddHours(-1), HourLines(H.AddHours(-1), 2));
        p.Append(Line("flash 19:10", EntryTiming.Hard, H.AddMinutes(10)));   // evenement insere avant le chargement de l'heure
        p.Append(Line("jingle 20:00", EntryTiming.Hard, H.AddHours(1)));     // prevu plus tard : l'heure passe devant
        p.InsertHour(H, HourLines(H, 4)); // lignes a 19:00, 19:04, 19:08, 19:12
        Titles(p).Should().Equal("top 18", "18 ligne 1", "top 19", "19 ligne 1", "19 ligne 2", "flash 19:10", "19 ligne 3", "jingle 20:00");
    }

    [Fact]
    public void Never_inserted_in_front_of_what_is_on_air_or_already_played()
    {
        var p = new Playlist();
        p.Append(Line("20 jouee", status: EntryStatus.Played));
        var later = p.Append(Line("20 a l'antenne", status: EntryStatus.Playing));
        later.LogHourUtc = H.AddHours(1);
        p.InsertHour(H, HourLines(H, 2));
        Titles(p).Should().Equal("20 jouee", "20 a l'antenne", "top 19", "19 ligne 1");
    }
}
