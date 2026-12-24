using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Recycler : un element deja passe revient en suivant sous la forme d'une copie ; l'original garde son historique.</summary>
public class PlaylistRecycleTests
{
    private static PlaylistEntry Entry(string title, EntryStatus status = EntryStatus.Queued) => new()
    {
        Kind = ItemKind.Music,
        Title = title,
        Artist = "A",
        FilePath = "/m/" + title + ".wav",
        DurationMs = 180_000,
        Cues = new CuePointsDto(0, 180_000, 12_000, null, 177_000, null, null, 0),
        Status = status,
        Note = status == EntryStatus.Played ? "log" : null,
    };

    [Fact]
    public void Recycle_inserts_a_pending_copy_right_after_the_current_item()
    {
        var pl = new Playlist();
        var played = pl.Append(Entry("A", EntryStatus.Played));
        var playing = pl.Append(Entry("B", EntryStatus.Playing));
        var next = pl.Append(Entry("C"));
        int version = pl.Version;

        var copy = pl.Recycle(played.Id);

        copy.Should().NotBeNull();
        copy!.Id.Should().NotBe(played.Id).And.NotBe(0);
        copy.Status.Should().Be(EntryStatus.Queued);
        copy.Title.Should().Be("A");
        copy.Cues.Should().Be(played.Cues);
        copy.Note.Should().Be("log · recyclé");
        pl.Snapshot().Select(e => e.Id).Should().Equal(played.Id, playing.Id, copy.Id, next.Id);
        pl.Snapshot().First(e => e.Id == played.Id).Status.Should().Be(EntryStatus.Played, "l'original reste dans l'historique");
        pl.Version.Should().BeGreaterThan(version);
    }

    [Fact]
    public void Recycle_refuses_pending_playing_or_unknown_items()
    {
        var pl = new Playlist();
        var playing = pl.Append(Entry("B", EntryStatus.Playing));
        var queued = pl.Append(Entry("C"));
        pl.Recycle(queued.Id).Should().BeNull("un element en attente n'a pas a etre recycle");
        pl.Recycle(playing.Id).Should().BeNull("l'element a l'antenne n'est pas termine");
        pl.Recycle(999).Should().BeNull();
        pl.Snapshot().Should().HaveCount(2);
    }

    [Fact]
    public void Recycle_appends_when_nothing_is_pending_and_accepts_skipped_or_failed_items()
    {
        var pl = new Playlist();
        var skipped = pl.Append(Entry("S", EntryStatus.Skipped));
        var failed = pl.Append(Entry("E", EntryStatus.Error));
        pl.Recycle(skipped.Id).Should().NotBeNull();
        pl.Recycle(failed.Id).Should().NotBeNull();
        // Chaque recyclage se place en suivant : le second passe devant la copie du premier.
        pl.Snapshot().Select(e => e.Title).Should().Equal("S", "E", "E", "S");
        pl.Snapshot().Skip(2).Should().OnlyContain(e => e.Status == EntryStatus.Queued && e.Timing == EntryTiming.Normal);
    }
}
