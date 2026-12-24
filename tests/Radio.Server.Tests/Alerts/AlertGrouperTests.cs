using FluentAssertions;
using Radio.Server.Core.Alerts;
using Xunit;

namespace Radio.Server.Tests.Alerts;

/// <summary>Anti-spam (ADR-0053) : horloge simulee, un tour par seconde comme la boucle du hub.</summary>
public sealed class AlertGrouperTests
{
    private static readonly TimeSpan Delay = TimeSpan.FromMinutes(5);
    private readonly AlertGrouper _g = new(Delay);
    private readonly List<AlertNotice> _sent = new();
    private DateTime _now = new(2026, 11, 5, 12, 0, 0, DateTimeKind.Utc);

    /// <summary>Avance seconde par seconde en faisant les tours.</summary>
    private void Advance(TimeSpan by)
    {
        var end = _now + by;
        do
        {
            _sent.AddRange(_g.Tick(_now));
            _now = _now.AddSeconds(1);
        }
        while (_now < end);
        _now = end;
        _sent.AddRange(_g.Tick(_now));
    }

    private void Problem(AlertEventDefinition ev, string subject = "", string? detail = "problème", string station = "RADIO", DateTime? since = null)
        => _g.Feed(AlertSignal.Problem(ev, station, detail, subject, since, _now));

    private void Resolved(AlertEventDefinition ev, string subject = "", string? detail = null, string station = "RADIO")
        => _g.Feed(AlertSignal.Resolved(ev, station, detail, subject, _now));

    [Fact]
    public void A_secours_without_source_is_a_warning_with_its_end_and_a_quick_edit_of_the_output_says_nothing()
    {
        AlertEvents.SecoursInactive.Severity.Should().Be(Radio.Server.Data.AlertSeverity.Warning);
        AlertEvents.SecoursInactive.Key.Should().Be("secours");
        AlertEvents.Find("secours").Should().BeSameAs(AlertEvents.SecoursInactive);

        Problem(AlertEvents.SecoursInactive, detail: "La sortie « web » vers /radio est désactivée");
        Advance(TimeSpan.FromSeconds(10));
        Resolved(AlertEvents.SecoursInactive);
        Advance(TimeSpan.FromMinutes(2));
        _sent.Should().BeEmpty("une sortie qu'on retouche ne vaut pas un message");

        Problem(AlertEvents.SecoursInactive, detail: "La sortie « web » vers /radio est désactivée");
        Advance(TimeSpan.FromSeconds(31));
        var opened = _sent.Should().ContainSingle().Subject;
        opened.Kind.Should().Be(AlertNoticeKind.Opened);
        var message = DiscordAlertMessage.Build(opened, new AlertStationInfo("RADIO", "Ma radio", TimeZoneInfo.Utc));
        message.Title.Should().Be("Flux de secours sans source");
        message.Description.Should().Contain("La sortie « web » vers /radio est désactivée", "un montage n'est pas un chemin de fichier : il garde sa barre");
        message.Fields.Should().Contain(f => f.Name == "Gravité" && f.Value == "Attention");

        Resolved(AlertEvents.SecoursInactive);
        Advance(TimeSpan.FromSeconds(31));
        var recovered = _sent.Last();
        recovered.Kind.Should().Be(AlertNoticeKind.Recovered);
        var end = DiscordAlertMessage.Build(recovered, new AlertStationInfo("RADIO", "Ma radio", TimeZoneInfo.Utc));
        end.Title.Should().Be("Flux de secours de nouveau prêt");
        end.Description.Should().StartWith("Flux de secours de nouveau prêt après ");
    }

    /// <summary>Un evenement ajoute au catalogue n'arrive pas dans les salons existants si personne ne coche sa case : le webhook le recoit tant qu'il ne l'a pas refuse.</summary>
    [Fact]
    public void A_webhook_saved_before_the_event_existed_receives_it_until_it_refuses_it()
    {
        var old = new Radio.Server.Data.AlertWebhookRow { Name = "ancien", Url = "x", Events = "silence,sortie", MinSeverity = Radio.Server.Data.AlertSeverity.Warning };
        AlertRule.From(old).Matches(AlertEvents.SecoursInactive, "RADIO").Should().BeTrue("il n'a pas pu refuser un evenement qui n'existait pas");
        AlertEvents.ChosenBy(old.Events).Should().Contain("secours").And.Contain("silence").And.NotContain("fichier");

        string refused = AlertEvents.ToStored(new[] { "silence" });
        AlertEvents.ChosenBy(refused).Should().Equal("silence");
        AlertRule.From(new Radio.Server.Data.AlertWebhookRow { Name = "n", Url = "x", Events = refused, MinSeverity = Radio.Server.Data.AlertSeverity.Warning }).Matches(AlertEvents.SecoursInactive, "RADIO").Should().BeFalse();

        string chosen = AlertEvents.ToStored(new[] { "silence", "secours" });
        chosen.Should().Be("silence,secours,!piges-envoi");
        AlertEvents.ChosenBy(chosen).Should().BeEquivalentTo("silence", "secours");
        AlertEvents.AircheckArchive.Severity.Should().Be(Radio.Server.Data.AlertSeverity.Warning, "l'antenne et l'enregistrement continuent");
        AlertEvents.AircheckArchive.OnByDefault.Should().BeTrue("ajouté après la publication : un webhook existant le reçoit tant qu'il ne l'a pas refusé");

        AlertRule.From(new Radio.Server.Data.AlertWebhookRow { Name = "n", Url = "x", Events = "silence", MinSeverity = Radio.Server.Data.AlertSeverity.Critical }).Matches(AlertEvents.SecoursInactive, "RADIO").Should().BeFalse("gravité Attention, sous le minimum du webhook");
    }

    [Fact]
    public void A_problem_is_announced_once_after_its_confirmation_and_not_repeated_while_it_lasts()
    {
        Problem(AlertEvents.Silence);
        Advance(TimeSpan.FromSeconds(4));
        _sent.Should().BeEmpty("confirmation de 5 s");
        Advance(TimeSpan.FromSeconds(1));
        _sent.Should().ContainSingle().Which.Kind.Should().Be(AlertNoticeKind.Opened);
        Advance(TimeSpan.FromHours(3));
        _sent.Should().HaveCount(1, "un probleme qui dure n'envoie rien de plus");
    }

    [Fact]
    public void The_end_message_gives_the_duration_from_the_real_start_after_a_short_stabilization()
    {
        var realStart = _now.AddSeconds(-10); // le detecteur declare le silence 10 s apres son debut
        Problem(AlertEvents.Silence, since: realStart);
        Advance(TimeSpan.FromMinutes(2));
        Resolved(AlertEvents.Silence);
        Advance(TimeSpan.FromSeconds(29));
        _sent.Should().HaveCount(1, "stabilisation : un retour d'une seconde n'est pas une fin");
        Advance(TimeSpan.FromSeconds(1));
        _sent.Should().HaveCount(2);
        var end = _sent[1];
        end.Kind.Should().Be(AlertNoticeKind.Recovered);
        end.Duration.Should().Be(TimeSpan.FromSeconds(130));
        AlertText.Duration(end.Duration!.Value).Should().Be("2 min 10");
        end.WasAnnounced.Should().BeTrue();
        end.Count.Should().Be(1);
    }

    [Fact]
    public void A_brief_isolated_problem_is_never_announced()
    {
        Problem(AlertEvents.OutputDown, "web");
        Advance(TimeSpan.FromSeconds(5));
        Resolved(AlertEvents.OutputDown, "web");
        Advance(TimeSpan.FromHours(1));
        _sent.Should().BeEmpty("une reconnexion de quelques secondes ne vaut pas un message");
    }

    [Fact]
    public void Brief_problems_that_keep_coming_back_are_announced_as_oscillating()
    {
        for (int i = 0; i < 3; i++)
        {
            Problem(AlertEvents.OutputDown, "web");
            Advance(TimeSpan.FromSeconds(5));
            if (i < 2)
            {
                Resolved(AlertEvents.OutputDown, "web");
                Advance(TimeSpan.FromSeconds(40));
            }
        }
        _sent.Should().ContainSingle().Which.Should().Match<AlertNotice>(n => n.Kind == AlertNoticeKind.Opened && n.Count == 3);
    }

    [Fact]
    public void An_oscillating_problem_makes_no_burst()
    {
        // 30 minutes : 20 s de panne, 40 s de retour, longtemps apres la confirmation des deux cotes.
        for (int i = 0; i < 30; i++)
        {
            Problem(AlertEvents.OutputDown, "web");
            Advance(TimeSpan.FromSeconds(25));
            Resolved(AlertEvents.OutputDown, "web");
            Advance(TimeSpan.FromSeconds(35));
        }
        Advance(TimeSpan.FromMinutes(10));
        _sent.Count.Should().BeLessThanOrEqualTo(2 + 6 + 1, "l'annonce et sa fin, puis un message par délai de 5 min, là où 60 messages seraient partis");
        _sent.Count.Should().BeGreaterThan(2, "un problème qui revient ne disparaît pas pour autant");
        _sent.Last().Kind.Should().Be(AlertNoticeKind.Recovered, "le dernier message dit que c'est fini");
        _sent.Skip(1).Zip(_sent.Skip(2), (a, b) => b.AtUtc - a.AtUtc).Should().OnlyContain(gap => gap >= Delay);
        _sent.Skip(2).Sum(n => n.Count).Should().Be(29, "rien n'est perdu : chaque panne suivante est comptée une fois");
    }

    [Fact]
    public void A_return_shorter_than_the_stabilization_keeps_the_same_episode_and_tells_it_in_one_update()
    {
        Problem(AlertEvents.Silence);
        Advance(TimeSpan.FromSeconds(10));
        _sent.Should().HaveCount(1);
        Resolved(AlertEvents.Silence);
        Advance(TimeSpan.FromSeconds(5));
        Problem(AlertEvents.Silence);
        Advance(TimeSpan.FromMinutes(5));
        _sent.Should().HaveCount(2);
        _sent[1].Kind.Should().Be(AlertNoticeKind.Update);
        _sent[1].Count.Should().Be(1);
        Advance(TimeSpan.FromMinutes(20));
        _sent.Should().HaveCount(2);
    }

    [Fact]
    public void A_problem_coming_back_right_after_its_end_waits_for_the_delay()
    {
        Problem(AlertEvents.GenerationFailed);
        Advance(TimeSpan.FromSeconds(1));
        Resolved(AlertEvents.GenerationFailed);
        Advance(TimeSpan.FromSeconds(30));
        _sent.Select(n => n.Kind).Should().Equal(AlertNoticeKind.Opened, AlertNoticeKind.Recovered);
        Problem(AlertEvents.GenerationFailed);
        Advance(TimeSpan.FromMinutes(4));
        _sent.Should().HaveCount(2, "moins de 5 min depuis le dernier message");
        Advance(TimeSpan.FromMinutes(1));
        _sent.Select(n => n.Kind).Should().Equal(AlertNoticeKind.Opened, AlertNoticeKind.Recovered, AlertNoticeKind.Opened);
    }

    [Fact]
    public void A_problem_that_came_and_went_during_the_delay_is_summarized_afterwards()
    {
        Problem(AlertEvents.GenerationFailed);
        Advance(TimeSpan.FromSeconds(1));
        Resolved(AlertEvents.GenerationFailed);
        Advance(TimeSpan.FromSeconds(30));
        Problem(AlertEvents.GenerationFailed);
        Advance(TimeSpan.FromSeconds(10));
        Resolved(AlertEvents.GenerationFailed);
        Advance(TimeSpan.FromMinutes(10));
        _sent.Should().HaveCount(3);
        _sent[2].Should().Match<AlertNotice>(n => n.Kind == AlertNoticeKind.Recovered && !n.WasAnnounced);
    }

    [Fact]
    public void Several_outputs_falling_together_make_one_message_and_end_together()
    {
        Problem(AlertEvents.OutputDown, "web", "web coupée");
        Problem(AlertEvents.OutputDown, "hd", "hd coupée");
        Advance(TimeSpan.FromSeconds(20));
        var opened = _sent.Should().ContainSingle().Subject;
        opened.Details.Should().BeEquivalentTo("web coupée", "hd coupée");
        opened.Count.Should().Be(1, "une seule panne, pas une oscillation");
        Advance(TimeSpan.FromMinutes(1));
        Resolved(AlertEvents.OutputDown, "web");
        Advance(TimeSpan.FromMinutes(1));
        _sent.Should().HaveCount(1, "hd reste coupée");
        Resolved(AlertEvents.OutputDown, "hd");
        Advance(TimeSpan.FromSeconds(30));
        _sent.Should().HaveCount(2);
        _sent[1].Kind.Should().Be(AlertNoticeKind.Recovered);
    }

    [Fact]
    public void Another_output_falling_later_gives_one_update_per_delay()
    {
        Problem(AlertEvents.OutputDown, "web", "web coupée");
        Advance(TimeSpan.FromSeconds(20));
        Problem(AlertEvents.OutputDown, "hd", "hd coupée");
        Advance(TimeSpan.FromMinutes(1));
        _sent.Should().HaveCount(1);
        Advance(TimeSpan.FromMinutes(4));
        _sent.Should().HaveCount(2);
        _sent[1].Kind.Should().Be(AlertNoticeKind.Update);
        _sent[1].Details.Should().Contain("hd coupée");
    }

    [Fact]
    public void A_daily_reminder_of_the_same_problem_is_sent_as_an_update()
    {
        Problem(AlertEvents.LowHorizon, detail: "jeudi");
        Advance(TimeSpan.FromSeconds(1));
        Advance(TimeSpan.FromHours(24));
        Problem(AlertEvents.LowHorizon, detail: "vendredi");
        Advance(TimeSpan.FromSeconds(1));
        _sent.Select(n => n.Kind).Should().Equal(AlertNoticeKind.Opened, AlertNoticeKind.Update);
        _sent[1].Details.Should().Equal("vendredi");
    }

    [Fact]
    public void Occurrences_first_goes_out_then_the_others_are_counted_in_one_message_per_delay()
    {
        _g.Feed(AlertSignal.Occurred(AlertEvents.UnreadableFile, "RADIO", "a.mp3", _now));
        Advance(TimeSpan.FromSeconds(1));
        _sent.Should().ContainSingle().Which.Should().Match<AlertNotice>(n => n.Kind == AlertNoticeKind.Occurred && n.Count == 1);
        for (int i = 0; i < 40; i++)
        {
            _g.Feed(AlertSignal.Occurred(AlertEvents.UnreadableFile, "RADIO", $"f{i}.mp3", _now));
            Advance(TimeSpan.FromSeconds(1));
        }
        _sent.Should().HaveCount(1);
        Advance(TimeSpan.FromMinutes(5));
        _sent.Should().HaveCount(2);
        _sent[1].Count.Should().Be(40);
        _sent[1].Details.Should().HaveCount(5, "les premiers noms, pas toute la liste");
        Advance(TimeSpan.FromHours(1));
        _sent.Should().HaveCount(2, "plus rien a dire");
    }

    [Fact]
    public void Stations_and_events_are_grouped_apart()
    {
        _g.Feed(AlertSignal.Occurred(AlertEvents.UnreadableFile, "RADIO", "a.mp3", _now));
        _g.Feed(AlertSignal.Occurred(AlertEvents.UnreadableFile, "AUTRE", "b.mp3", _now));
        _g.Feed(AlertSignal.Occurred(AlertEvents.ServerStarted, null, "démarré", _now));
        Advance(TimeSpan.FromSeconds(1));
        _sent.Select(n => (n.StationCode, n.Event.Key)).Should().BeEquivalentTo(new (string?, string)[] { ("RADIO", "fichier"), ("AUTRE", "fichier"), (null, "demarrage") });
    }

    [Fact]
    public void A_cancelled_problem_closes_without_a_message_and_an_end_without_start_says_nothing()
    {
        Problem(AlertEvents.Silence);
        Advance(TimeSpan.FromSeconds(10));
        _sent.Should().HaveCount(1);
        _g.Feed(AlertSignal.Cancelled(AlertEvents.Silence, "RADIO", "", _now));
        Advance(TimeSpan.FromHours(1));
        _sent.Should().HaveCount(1, "la station s'est arretee : son silence ne « revient » pas");

        Resolved(AlertEvents.OutputDown, "web");
        Advance(TimeSpan.FromHours(1));
        _sent.Should().HaveCount(1, "une fin sans debut connu ne dit rien");
    }

    [Fact]
    public void The_stabilization_never_exceeds_a_short_delay()
    {
        var g = new AlertGrouper(TimeSpan.FromSeconds(10));
        var t = _now;
        g.Feed(AlertSignal.Problem(AlertEvents.GenerationFailed, "RADIO", "x", atUtc: t));
        g.Tick(t).Should().ContainSingle();
        g.Feed(AlertSignal.Resolved(AlertEvents.GenerationFailed, "RADIO", atUtc: t.AddSeconds(1)));
        g.Tick(t.AddSeconds(10)).Should().BeEmpty();
        g.Tick(t.AddSeconds(11)).Should().ContainSingle().Which.Kind.Should().Be(AlertNoticeKind.Recovered);
    }

    [Theory]
    [InlineData(12, "12 s")]
    [InlineData(130, "2 min 10")]
    [InlineData(3900, "1 h 05 min")]
    [InlineData(93600, "1 j 2 h")]
    public void Durations_are_written_for_a_human(int seconds, string expected)
        => AlertText.Duration(TimeSpan.FromSeconds(seconds)).Should().Be(expected);
}
