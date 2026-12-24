using FluentAssertions;
using Radio.Automation;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Bouche-trou en plusieurs titres (complement ADR-0011 du 2026-09-29) sur le moteur reel : une suite rendue par la source est
/// enchainee dans l'ordre avant l'heure fixe et seul le dernier titre est coupe par le top ; une suite qui ne couvre pas le trou est
/// completee par une nouvelle demande quand le premier titre se termine ; le journal dit la source et le nombre de titres.
/// </summary>
[Collection(HardTimeCollection.Name)]
public sealed class GapFillTests : HardTimeFixture
{
    private static readonly TimeSpan OnTheHour = TimeSpan.FromMilliseconds(20);

    private static AutomationOptions Options(TimeSpan? preload = null, TimeSpan? gapMin = null)
        => new(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false, HardPreloadLead: preload, GapFillMinimum: gapMin);

    [Fact]
    public async Task A_long_gap_is_filled_by_several_titles_in_order_and_only_the_last_one_is_cut_on_the_hour()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-6));
        var last = Add("fin de l'heure", 0.6);
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        var after = Add("heure suivante", 1);
        var asked = new List<GapFillRequest>();
        using var engine = Engine(clock, Options());
        engine.GapFiller = (req, ct) =>
        {
            lock (asked) asked.Add(req);
            return Task.FromResult<GapFill?>(new GapFill(new[] { Item("titre 1", 2), Item("titre 2", 2), Item("titre 3", 3) }, "musique de l'heure : Nouveautés"));
        };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => StartOf(top.Id) is not null, 8, "le top part");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour, "le top part a l'heure, bouche-trou ou pas");

        var fillers = Playlist.Snapshot().Where(e => e.Origin == EntryOrigin.Filler).ToList();
        fillers.Select(e => e.Title).Should().Equal("titre 1", "titre 2", "titre 3");
        var order = Playlist.Snapshot().Select(e => e.Id).ToList();
        order.IndexOf(fillers[2].Id).Should().Be(order.IndexOf(top.Id) - 1, "la suite est inseree juste avant l'heure fixe, dans son ordre");
        StartOf(fillers[0].Id)!.Value.Should().BeAfter(StartOf(last.Id)!.Value);
        StartOf(fillers[1].Id)!.Value.Should().BeAfter(StartOf(fillers[0].Id)!.Value);
        StartOf(fillers[2].Id)!.Value.Should().BeAfter(StartOf(fillers[1].Id)!.Value).And.BeBefore(Hour);
        await WaitUntil(() => Events().Any(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == fillers[2].Id), 2, "le dernier titre est coupe en fondu par le top");
        Events().Should().NotContain(e => e.Kind == EntryEventKind.Cut && (e.Entry.Id == fillers[0].Id || e.Entry.Id == fillers[1].Id), "les premiers passent en entier");
        lock (asked)
        {
            asked.Should().ContainSingle("la suite couvre le trou : une seule demande");
            asked[0].Gap.Should().BeCloseTo(TimeSpan.FromSeconds(6 - 0.45), TimeSpan.FromMilliseconds(250));
            asked[0].HardTimeUtc.Should().Be(Hour);
            asked[0].GapStartUtc.Should().BeCloseTo(Hour.AddSeconds(-5.55), TimeSpan.FromMilliseconds(250));
        }
        Incidents().Should().Contain(i => i.Message.StartsWith("Bouche-trou (musique de l'heure : Nouveautés, 3 titres) avant l'heure fixe 21:00 : trou de 0:05 (« titre 1 », « titre 2 », « titre 3 »)"));
        await WaitUntil(() => StartOf(after.Id) is not null, 3, "la suite apres le top");
    }

    [Fact]
    public async Task A_fill_that_does_not_cover_the_gap_is_completed_by_a_new_request_when_its_title_ends()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-6));
        Add("fin de l'heure", 0.6);
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        var asked = new List<(GapFillRequest Request, DateTime At)>();
        using var engine = Engine(clock, Options(preload: TimeSpan.FromSeconds(1.5), gapMin: TimeSpan.FromSeconds(1)));
        engine.GapFiller = (req, ct) =>
        {
            int n;
            lock (asked) { asked.Add((req, clock.UtcNow)); n = asked.Count; }
            // Premiere demande : la source n'a qu'un titre court (rotation epuisee) ; la suivante couvre le reste.
            return Task.FromResult<GapFill?>(n == 1 ? GapFill.Of(Item("titre court", 2.5), "catégorie A") : GapFill.Of(Item("complément", 5), "catégorie B"));
        };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => StartOf(top.Id) is not null, 8, "le top part");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour);

        var fillers = Playlist.Snapshot().Where(e => e.Origin == EntryOrigin.Filler).ToList();
        fillers.Select(e => e.Title).Should().Equal("titre court", "complément");
        var first = StartOf(fillers[0].Id)!.Value;
        StartOf(fillers[1].Id)!.Value.Should().BeCloseTo(first + TimeSpan.FromSeconds(2.35), TimeSpan.FromMilliseconds(100), "le complement enchaine au segue du premier");
        await WaitUntil(() => Events().Any(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == fillers[1].Id), 2, "le complement est coupe par le top");
        lock (asked)
        {
            asked.Should().HaveCount(2);
            asked[1].At.Should().BeAfter(first, "la seconde demande vient pendant le premier titre, a l'approche de sa fin");
            asked[1].Request.Gap.Should().BeCloseTo(TimeSpan.FromSeconds(5.55 - 2.35), TimeSpan.FromMilliseconds(300), "le reste du trou");
        }
        Incidents().Where(i => i.Message.StartsWith("Bouche-trou (")).Should().HaveCount(2);
    }
}
