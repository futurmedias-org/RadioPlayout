using FluentAssertions;
using Radio.Client.Core;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Regles de mise a jour du poste (ADR-0037) : decision pure selon la situation, periodicite, libelles ; derivation de l'adresse du flux.</summary>
public class UpdatePolicyTests
{
    private static UpdateSituation Situation(UpdateStage stage, bool installed = true, bool feed = true, bool antenna = false, bool postponed = false)
        => new(installed, feed, stage, antenna, postponed);

    [Fact]
    public void Nothing_to_do_when_up_to_date_idle_or_checking()
    {
        UpdatePolicy.Decide(Situation(UpdateStage.UpToDate)).Should().Be(UpdateAction.None);
        UpdatePolicy.Decide(Situation(UpdateStage.Idle)).Should().Be(UpdateAction.None);
        UpdatePolicy.Decide(Situation(UpdateStage.Checking)).Should().Be(UpdateAction.None);
        UpdatePolicy.Decide(Situation(UpdateStage.Downloading)).Should().Be(UpdateAction.None, "le telechargement est en cours, rien de plus a decider");
    }

    [Fact]
    public void Update_found_is_downloaded_right_away_whether_or_not_an_antenna_is_open()
    {
        UpdatePolicy.Decide(Situation(UpdateStage.Available)).Should().Be(UpdateAction.Download);
        UpdatePolicy.Decide(Situation(UpdateStage.Available, antenna: true)).Should().Be(UpdateAction.Download, "le telechargement est silencieux, il ne gene pas l'antenne");
    }

    [Fact]
    public void Downloaded_on_the_connect_screen_offers_to_restart()
    {
        UpdatePolicy.Decide(Situation(UpdateStage.Downloaded)).Should().Be(UpdateAction.OfferRestart);
    }

    [Fact]
    public void Downloaded_while_an_antenna_is_open_waits_for_exit_and_never_restarts()
    {
        UpdatePolicy.Decide(Situation(UpdateStage.Downloaded, antenna: true)).Should().Be(UpdateAction.ApplyAtExit);
        UpdatePolicy.Decide(Situation(UpdateStage.Downloaded, antenna: true, postponed: true)).Should().Be(UpdateAction.ApplyAtExit);
    }

    [Fact]
    public void Postponed_update_waits_for_exit_even_on_the_connect_screen()
    {
        UpdatePolicy.Decide(Situation(UpdateStage.Downloaded, postponed: true)).Should().Be(UpdateAction.ApplyAtExit);
    }

    [Fact]
    public void Not_installed_only_reports_whatever_the_stage()
    {
        foreach (var stage in Enum.GetValues<UpdateStage>())
            UpdatePolicy.Decide(Situation(stage, installed: false)).Should().Be(UpdateAction.ReportNotInstalled, $"hors installateur, rien n'est tente ({stage})");
    }

    [Fact]
    public void No_feed_only_reports()
    {
        UpdatePolicy.Decide(Situation(UpdateStage.Idle, feed: false)).Should().Be(UpdateAction.ReportNoFeed);
        UpdatePolicy.Decide(Situation(UpdateStage.Downloaded, feed: false)).Should().Be(UpdateAction.ReportNoFeed);
    }

    [Fact]
    public void Feed_error_is_only_logged()
    {
        UpdatePolicy.Decide(Situation(UpdateStage.Failed)).Should().Be(UpdateAction.LogError);
        UpdatePolicy.Decide(Situation(UpdateStage.Failed, antenna: true)).Should().Be(UpdateAction.LogError);
    }

    [Fact]
    public void Periodic_check_is_due_when_never_checked_or_after_six_hours()
    {
        var now = new DateTimeOffset(2026, 9, 24, 12, 0, 0, TimeSpan.FromHours(2));
        UpdatePolicy.CheckInterval.Should().Be(TimeSpan.FromHours(6));
        UpdatePolicy.IsCheckDue(null, now).Should().BeTrue();
        UpdatePolicy.IsCheckDue(now.AddHours(-5).AddMinutes(-59), now).Should().BeFalse();
        UpdatePolicy.IsCheckDue(now.AddHours(-6), now).Should().BeTrue();
        UpdatePolicy.IsCheckDue(now.AddMinutes(-10), now, TimeSpan.FromMinutes(5)).Should().BeTrue("periode injectable pour les tests");
    }

    [Fact]
    public void Status_line_reads_like_the_specification()
    {
        UpdatePolicy.StatusLine(UpdateStage.Downloading, "0.2.1", "0.2.2", 43, null).Should().Be("Mise à jour 0.2.1 → 0.2.2 disponible : téléchargement… 43 %");
        UpdatePolicy.StatusLine(UpdateStage.Available, "0.2.1", "0.2.2", 0, null).Should().Be("Mise à jour 0.2.1 → 0.2.2 disponible : téléchargement…");
        UpdatePolicy.StatusLine(UpdateStage.Downloaded, "0.2.1", "0.2.2", 100, null).Should().Be("Mise à jour 0.2.1 → 0.2.2 téléchargée.");
        UpdatePolicy.StatusLine(UpdateStage.UpToDate, "0.2.1", null, 0, null).Should().Be("Poste à jour (0.2.1).");
        UpdatePolicy.StatusLine(UpdateStage.Failed, "0.2.1", null, 0, "flux introuvable").Should().Contain("impossible").And.Contain("flux introuvable");
        UpdatePolicy.StatusLine(UpdateStage.Idle, "0.2.1", null, 0, null).Should().BeEmpty();
    }

    // ------------------------------------------------------------------ configuration du poste

    [Fact]
    public void Update_url_defaults_to_the_server_address_plus_updates()
    {
        new ClientConfig { ServerUrl = "http://serveur:8080" }.EffectiveUpdateUrl.Should().Be("http://serveur:8080/updates/");
        new ClientConfig { ServerUrl = "http://serveur:8080/" }.EffectiveUpdateUrl.Should().Be("http://serveur:8080/updates/", "pas de double barre");
        new ClientConfig { ServerUrl = "https://radio.example.org/antenne" }.EffectiveUpdateUrl.Should().Be("https://radio.example.org/antenne/updates/");
        new ClientConfig().EffectiveUpdateUrl.Should().BeNull("sans serveur, pas de flux");
        new ClientConfig { ServerUrl = "serveur:8080" }.EffectiveUpdateUrl.Should().BeNull("adresse sans schema : pas de flux devine");
    }

    [Fact]
    public void Explicit_update_url_wins_and_always_ends_with_a_slash()
    {
        new ClientConfig { ServerUrl = "http://serveur:8080", UpdateUrl = "http://cdn.example.org/radio/flux" }.EffectiveUpdateUrl.Should().Be("http://cdn.example.org/radio/flux/");
        new ClientConfig { ServerUrl = "http://serveur:8080", UpdateUrl = "  http://cdn.example.org/radio/flux/  " }.EffectiveUpdateUrl.Should().Be("http://cdn.example.org/radio/flux/");
        new ClientConfig { ServerUrl = "http://serveur:8080", UpdateUrl = "   " }.EffectiveUpdateUrl.Should().Be("http://serveur:8080/updates/", "une adresse blanche vaut vide");
        ClientConfig.DeriveUpdateUrl(null, null).Should().BeNull();
    }

    [Fact]
    public void Update_url_is_persisted_and_validated()
    {
        var cfg = new ClientConfig { ServerUrl = "http://serveur:8080", UpdateUrl = "http://cdn.example.org/flux/" };
        var again = ClientConfig.Parse(cfg.ToJson());
        again.UpdateUrl.Should().Be("http://cdn.example.org/flux/");
        again.Validate().Should().BeEmpty();
        new ClientConfig { ServerUrl = "http://serveur:8080" }.ToJson().Should().Contain("\"updateUrl\": null", "le champ existe dans le fichier, vide = deduit du serveur");
        new ClientConfig { ServerUrl = "http://serveur:8080", UpdateUrl = "pas-une-adresse" }.Validate().Should().ContainSingle(e => e.Contains("mises à jour"));
    }
}
