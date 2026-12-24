using FluentAssertions;
using Radio.Automation;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Les trois pannes du staging du 25/09 (heures fixes Hard en position 0, heure chargee a H:55 derriere les restes de l'heure en
/// cours), rejouees sur le moteur reel. Elles echouaient toutes les trois avant le complement ADR-0011 du 2026-09-27.
/// </summary>
[Collection(HardTimeCollection.Name)]
public sealed class HardTimeStagingTests : HardTimeFixture
{
    /// <summary>
    /// 20:54:37 « Musa Mawela - Durban » (367 s) deborde de l'heure, le player B tient deja l'element suivant : a 21:00:00 rien ne se
    /// passe, a 21:00:12 « heure fixe 19:00:00 depassee », le top est saute. Cause : le top n'etait jamais precharge, et a l'heure
    /// FireHard ne trouvait aucun slot libre (A a l'antenne, B et C precharges) et recommencait a chaque tick jusqu'a depasser sa duree.
    /// </summary>
    [Fact]
    public async Task Top_plays_on_the_hour_when_the_current_title_overruns_and_the_other_players_are_preloaded()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-2.5));
        var durban = Add("Durban", 6);                 // deborde de l'heure de 3,5 s
        var rest1 = Add("reste 1", 1);
        var rest2 = Add("reste 2", 1);
        var rest3 = Add("reste 3", 1);
        var top = Add("TOP HORAIRE", 0.6, EntryTiming.Hard, Hour);
        var after = Add("apres le top", 1);
        using var engine = Engine(clock);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => Get(top.Id).Status is not (EntryStatus.Queued or EntryStatus.Loaded), 6, "le top doit partir (ou etre saute)");
        Incidents().Should().NotContain(i => i.Message.Contains("depass") || i.Message.Contains("dépass"), "le top ne doit jamais etre saute faute de player");
        await WaitUntil(() => StartOf(top.Id) is not null, 2, "evenement de depart du top");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, TimeSpan.FromMilliseconds(20), "le top part a 21:00:00 pile");
        await WaitUntil(() => Events().Any(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == durban.Id), 2, "le titre qui deborde est coupe en fondu");
        foreach (var r in new[] { rest1, rest2, rest3 }) Get(r.Id).Status.Should().Be(EntryStatus.Skipped, "restes de l'heure precedente, sautes a l'heure fixe");
        await WaitUntil(() => StartOf(after.Id) is not null, 3, "l'heure enchaine apres son top");
    }

    /// <summary>
    /// 19:58:52 a 19:59:24 : huit jingles de l'heure suivante (positions 2+, apres son top) joues avant le top, l'element de fin de
    /// l'heure (« Better Days ») jamais joue. Cause : l'auto float du backtiming comblait le trou avant l'heure fixe avec les elements
    /// courts qui la suivaient, et deplacait apres elle l'element qui aurait deborde.
    /// </summary>
    [Fact]
    public async Task Lines_of_the_next_hour_never_play_before_its_top_when_the_hour_runs_dry()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-2.6));
        var betterDays = Add("Better Days", 1);         // fin de l'heure : 0,85 s d'antenne, puis un trou de 1,75 s avant le top
        var top = Add("TOP HORAIRE", 0.6, EntryTiming.Hard, Hour);
        var jingles = Enumerable.Range(1, 4).Select(i => Add($"Sweeper {i}", 0.4)).ToList();
        var song = Add("Une seule vie", 3);
        using var engine = Engine(clock);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => StartOf(top.Id) is not null, 6, "le top doit partir");
        await WaitUntil(() => StartOf(jingles[0].Id) is not null, 3, "l'heure suivante enchaine apres son top");
        var topStart = StartOf(top.Id)!.Value;
        foreach (var j in jingles.Append(song))
        {
            var s = StartOf(j.Id);
            if (s is not null) s.Value.Should().BeAfter(topStart, $"« {j.Title} » est apres le top dans la playlist : jamais avant lui");
        }
        Playlist.Snapshot().Select(e => e.Id).Should().Equal(new[] { betterDays.Id, top.Id }.Concat(jingles.Select(j => j.Id)).Append(song.Id), "l'ordre de la playlist fait foi");
        StartOf(betterDays.Id).Should().NotBeNull("la fin de l'heure est jouee, pas deplacee apres le top");
        StartOf(betterDays.Id)!.Value.Should().BeBefore(topStart);
        topStart.Should().BeCloseTo(Hour, TimeSpan.FromMilliseconds(20));
    }

    /// <summary>
    /// 19:59:46 « SILENCE », 19:59:53 « Reprise d'antenne sur TopHoraireReseaux » : la reprise de secours de la securite d'antenne
    /// (ResumeAtCurrentTime) prenait l'heure fixe comme element « theoriquement a l'antenne » et la lancait 7 s trop tot.
    /// </summary>
    [Fact]
    public async Task Rescue_resume_after_a_silence_never_starts_the_top_before_its_time()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-3));
        var last = Add("fin de l'heure", 0.5);
        var top = Add("TopHoraireReseaux", 0.6, EntryTiming.Hard, Hour);
        var next = Add("Angèle - Une seule vie", 4); // plus long que le trou : rien a avancer devant le top
        using var engine = Engine(clock);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => Get(last.Id).Status == EntryStatus.Played, 3, "fin de l'heure jouee, puis silence");
        await Task.Delay(300);
        engine.ResumeAtCurrentTime(TimeSpan.FromMilliseconds(500)); // palier de la securite d'antenne, environ 2 s avant l'heure
        await WaitUntil(() => StartOf(top.Id) is not null, 5, "le top doit partir");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, TimeSpan.FromMilliseconds(20), "la reprise de secours ne lance jamais une heure fixe en avance");
        await WaitUntil(() => StartOf(next.Id) is not null, 3, "la suite apres le top");
        StartOf(next.Id)!.Value.Should().BeAfter(StartOf(top.Id)!.Value);
    }
}
