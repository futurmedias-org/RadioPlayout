using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Retention des lignes jouees (retour staging du 2026-09-23 : « j'ai la playlist depuis minuit ; il faudrait juste l'heure ») :
/// l'heure locale en cours seulement, plafond, jamais la ligne a l'antenne ni la suite.
/// </summary>
public class PlaylistRetentionTests
{
    private static readonly TimeZoneInfo Plus2 = TimeZoneInfo.CreateCustomTimeZone("test+02", TimeSpan.FromHours(2), "UTC+2", "UTC+2");
    private static readonly TimeZoneInfo Plus530 = TimeZoneInfo.CreateCustomTimeZone("test+0530", new TimeSpan(5, 30, 0), "UTC+5:30", "UTC+5:30");
    private static readonly DateTime HourStart = new(2026, 9, 23, 13, 0, 0, DateTimeKind.Utc); // 15:00 a Paris

    private static PlaylistEntry Entry(string title, EntryStatus status, DateTime? endedUtc = null) => new()
    {
        Kind = ItemKind.Music,
        Title = title,
        Artist = "A",
        FilePath = "/m/" + title + ".wav",
        DurationMs = 180_000,
        Cues = new CuePointsDto(0, 180_000, null, null, 177_000, null, null, 0),
        Status = status,
        EndedAtUtc = endedUtc,
        StartedAtUtc = endedUtc?.AddMinutes(-3),
    };

    [Fact]
    public void RemovePlayed_removes_only_done_entries_and_bumps_the_version_once()
    {
        var pl = new Playlist();
        pl.Append(Entry("A", EntryStatus.Played));
        pl.Append(Entry("B", EntryStatus.Skipped));
        pl.Append(Entry("C", EntryStatus.Error));
        pl.Append(Entry("D", EntryStatus.Playing));
        pl.Append(Entry("E", EntryStatus.Loaded));
        pl.Append(Entry("F", EntryStatus.Queued));
        int version = pl.Version;
        int changed = 0;
        pl.Changed += () => changed++;

        pl.RemovePlayed().Should().Be(3);

        pl.Snapshot().Select(e => e.Title).Should().Equal(new[] { "D", "E", "F" }, "la ligne a l'antenne, la prechargee et la suite restent");
        pl.Version.Should().Be(version + 1);
        changed.Should().Be(1, "une seule notification pour les abonnes (magasin, WebSocket)");

        pl.RemovePlayed().Should().Be(0);
        pl.Version.Should().Be(version + 1, "rien retire : pas de version, pas d'ecriture");
        changed.Should().Be(1);
    }

    [Fact]
    public void RemovePlayed_with_a_predicate_keeps_the_other_done_entries()
    {
        var pl = new Playlist();
        var a = pl.Append(Entry("A", EntryStatus.Played));
        var b = pl.Append(Entry("B", EntryStatus.Played));
        pl.Append(Entry("C", EntryStatus.Queued));
        pl.RemovePlayed(e => e.Id == a.Id).Should().Be(1);
        pl.Snapshot().Select(e => e.Id).Should().Equal(b.Id, pl.Snapshot()[1].Id);
        // Le predicat ne peut pas retirer une ligne en attente meme s'il le demande.
        pl.RemovePlayed(_ => true).Should().Be(1);
        pl.Snapshot().Should().ContainSingle(e => e.Title == "C");
    }

    [Fact]
    public void ClearPending_removes_queued_and_loaded_only()
    {
        var pl = new Playlist();
        pl.Append(Entry("A", EntryStatus.Played));
        pl.Append(Entry("B", EntryStatus.Playing));
        pl.Append(Entry("C", EntryStatus.Loaded));
        pl.Append(Entry("D", EntryStatus.Queued));
        int version = pl.Version;
        pl.ClearPending().Should().Be(2);
        pl.Snapshot().Select(e => e.Title).Should().Equal("A", "B");
        pl.Version.Should().Be(version + 1);
        pl.ClearPending().Should().Be(0);
        pl.Version.Should().Be(version + 1);
    }

    [Fact]
    public void HourStartUtc_follows_the_station_time_zone()
    {
        var now = new DateTime(2026, 9, 23, 13, 20, 0, DateTimeKind.Utc);
        PlaylistRetention.HourStartUtc(now, TimeZoneInfo.Utc).Should().Be(HourStart);
        PlaylistRetention.HourStartUtc(now, Plus2).Should().Be(HourStart, "15:20 a Paris : l'heure locale a commence a 15:00, soit 13:00 UTC");
        PlaylistRetention.HourStartUtc(now, Plus530).Should().Be(new DateTime(2026, 9, 23, 12, 30, 0, DateTimeKind.Utc), "18:50 en Inde : l'heure locale a commence a 18:00, soit 12:30 UTC");
        PlaylistRetention.HourStartUtc(HourStart, Plus2).Should().Be(HourStart, "pile a l'heure : rien d'ecoule");
        PlaylistRetention.HourStartUtc(new DateTime(2026, 9, 23, 22, 59, 59, DateTimeKind.Utc), Plus2).Should().Be(new DateTime(2026, 9, 23, 22, 0, 0, DateTimeKind.Utc), "00:59:59 local le lendemain : l'heure locale a commence a minuit, 22:00 UTC");
    }

    [Fact]
    public void Apply_removes_played_lines_of_previous_hours_and_keeps_the_current_hour()
    {
        var pl = new Playlist();
        pl.Append(Entry("A", EntryStatus.Played, HourStart.AddMinutes(-2)));
        pl.Append(Entry("B", EntryStatus.Skipped, HourStart.AddSeconds(-1)));
        var noTimes = Entry("N", EntryStatus.Skipped);
        pl.Append(noTimes);
        var scheduledOnly = Entry("S", EntryStatus.Skipped);
        scheduledOnly.ScheduledAtUtc = HourStart.AddMinutes(-20);
        pl.Append(scheduledOnly);
        pl.Append(Entry("C", EntryStatus.Played, HourStart));
        pl.Append(Entry("D", EntryStatus.Error, HourStart.AddMinutes(5)));
        pl.Append(Entry("E", EntryStatus.Playing, null));
        pl.Append(Entry("F", EntryStatus.Queued));

        int removed = PlaylistRetention.Apply(pl, HourStart.AddMinutes(20), Plus2);

        removed.Should().Be(4);
        pl.Snapshot().Select(e => e.Title).Should().Equal(new[] { "C", "D", "E", "F" },
            "une fin pile au debut de l'heure reste ; une ligne terminee sans aucun horodatage est ancienne ; l'heure planifiee sert de repli");
        // Passage a l'heure suivante : l'heure precedente disparait d'un coup, la ligne a l'antenne et la suite restent.
        PlaylistRetention.Apply(pl, HourStart.AddHours(1).AddSeconds(1), Plus2).Should().Be(2);
        pl.Snapshot().Select(e => e.Title).Should().Equal("E", "F");
    }

    [Fact]
    public void Apply_caps_the_number_of_played_lines_kept_in_the_hour()
    {
        var pl = new Playlist();
        for (int i = 0; i < 50; i++) pl.Append(Entry("P" + i, EntryStatus.Played, HourStart.AddMinutes(1 + i)));
        pl.Append(Entry("E", EntryStatus.Playing));
        pl.Append(Entry("F", EntryStatus.Queued));

        PlaylistRetention.Apply(pl, HourStart.AddMinutes(55), Plus2).Should().Be(10, "plafond par defaut : 40 lignes jouees");

        var titles = pl.Snapshot().Select(e => e.Title).ToList();
        titles.Take(40).Should().Equal(Enumerable.Range(10, 40).Select(i => "P" + i), "les plus anciennes partent, l'ordre reste");
        titles.Skip(40).Should().Equal("E", "F");

        PlaylistRetention.Apply(pl, HourStart.AddMinutes(55), Plus2, maxPlayed: 0).Should().Be(40);
        pl.Snapshot().Select(e => e.Title).Should().Equal("E", "F");
        PlaylistRetention.Apply(pl, HourStart.AddMinutes(56), Plus2).Should().Be(0, "rien a faire : pas de version, pas d'ecriture");
    }

    [Fact]
    public void Apply_never_touches_playing_loaded_or_queued_lines_even_when_they_look_old()
    {
        var pl = new Playlist();
        var playing = Entry("E", EntryStatus.Playing);
        playing.StartedAtUtc = HourStart.AddDays(-1);
        pl.Append(playing);
        var loaded = Entry("L", EntryStatus.Loaded);
        loaded.ScheduledAtUtc = HourStart.AddDays(-1);
        pl.Append(loaded);
        var queued = Entry("Q", EntryStatus.Queued);
        queued.FixedTimeUtc = HourStart.AddDays(-1);
        pl.Append(queued);
        int version = pl.Version;

        PlaylistRetention.Apply(pl, HourStart.AddMinutes(30), TimeZoneInfo.Utc, maxPlayed: 0).Should().Be(0);

        pl.Snapshot().Should().HaveCount(3);
        pl.Version.Should().Be(version);
    }
}
