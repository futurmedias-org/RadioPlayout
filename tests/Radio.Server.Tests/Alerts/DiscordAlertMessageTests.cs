using System.Text.Json;
using FluentAssertions;
using Radio.Server.Core.Alerts;
using Xunit;

namespace Radio.Server.Tests.Alerts;

/// <summary>Ce qui part vers Discord (ADR-0053) : francais clair, couleur selon la gravite, aucune mention possible, aucun chemin ni adresse interne.</summary>
public sealed class DiscordAlertMessageTests
{
    private static readonly TimeZoneInfo Paris = Radio.Server.Core.Scheduling.GridResolver.FindTimeZone("Europe/Paris");
    private static readonly AlertStationInfo Station = new("RADIO", "Ma radio", Paris);
    private static readonly DateTime At = new(2026, 11, 5, 12, 34, 56, DateTimeKind.Utc);

    private static JsonElement Embed(AlertNotice notice) => EmbedFor(notice, Station);

    private static JsonElement EmbedFor(AlertNotice notice, AlertStationInfo? station)
        => JsonDocument.Parse(DiscordAlertMessage.Payload(new[] { DiscordAlertMessage.Build(notice, station) })).RootElement.GetProperty("embeds")[0];

    private static string Field(JsonElement embed, string name)
        => embed.GetProperty("fields").EnumerateArray().First(f => f.GetProperty("name").GetString() == name).GetProperty("value").GetString()!;

    [Fact]
    public void A_problem_shows_station_local_time_event_severity_and_detail()
    {
        var e = Embed(new AlertNotice(AlertEvents.Silence, AlertNoticeKind.Opened, "RADIO", new[] { "Plus aucun son à l'antenne." }, 1, At.AddSeconds(-15), At));
        e.GetProperty("title").GetString().Should().Be("Silence à l'antenne");
        e.GetProperty("description").GetString().Should().Be("Plus aucun son à l'antenne.");
        e.GetProperty("color").GetInt32().Should().Be(DiscordAlertMessage.ColorCritical);
        e.GetProperty("timestamp").GetString().Should().Be("2026-11-05T12:34:56Z");
        Field(e, "Station").Should().Be("Ma radio (RADIO)");
        Field(e, "Heure de la station").Should().Be("05/11/2026 13:34:56", "heure de Paris en novembre");
        Field(e, "Événement").Should().Be("Silence à l'antenne");
        Field(e, "Gravité").Should().Be("Critique");
        Field(e, "Depuis").Should().Be("05/11 13:34:41");
    }

    [Theory]
    [InlineData("silence", DiscordAlertMessage.ColorCritical)]
    [InlineData("fichier", DiscordAlertMessage.ColorWarning)]
    [InlineData("demarrage", DiscordAlertMessage.ColorInfo)]
    public void The_color_follows_the_severity(string key, int color)
        => Embed(new AlertNotice(AlertEvents.Find(key)!, AlertNoticeKind.Occurred, "RADIO", Array.Empty<string>(), 1, At, At)).GetProperty("color").GetInt32().Should().Be(color);

    [Fact]
    public void An_end_is_green_and_says_how_long_it_lasted()
    {
        var e = Embed(new AlertNotice(AlertEvents.Silence, AlertNoticeKind.Recovered, "RADIO", Array.Empty<string>(), 1, At.AddSeconds(-130), At, TimeSpan.FromSeconds(130)));
        e.GetProperty("title").GetString().Should().Be("Retour du son");
        e.GetProperty("description").GetString().Should().Be("Retour du son après 2 min 10.");
        e.GetProperty("color").GetInt32().Should().Be(DiscordAlertMessage.ColorRecovered);
        Field(e, "Gravité").Should().Be("Rétabli");
        e.GetProperty("fields").EnumerateArray().Select(f => f.GetProperty("name").GetString()).Should().NotContain("Depuis");
    }

    [Fact]
    public void Oscillation_and_grouped_occurrences_are_written_out()
    {
        Embed(new AlertNotice(AlertEvents.OutputDown, AlertNoticeKind.Opened, "RADIO", new[] { "La sortie « web » est coupée." }, 4, At, At)).GetProperty("description").GetString()
            .Should().Contain("revient sans cesse : 4 fois");
        Embed(new AlertNotice(AlertEvents.OutputDown, AlertNoticeKind.Recovered, "RADIO", Array.Empty<string>(), 4, At, At, TimeSpan.FromMinutes(5))).GetProperty("description").GetString()
            .Should().Contain("Sortie reconnectée après 5 min 00").And.Contain("4 fois");
        var grouped = Embed(new AlertNotice(AlertEvents.UnreadableFile, AlertNoticeKind.Occurred, "RADIO", new[] { "a.mp3", "b.mp3" }, 12, At, At));
        grouped.GetProperty("title").GetString().Should().Be("Fichier illisible (12 fois)");
        grouped.GetProperty("description").GetString().Should().Contain("… et 10 autre(s)");
    }

    [Fact]
    public void Mentions_can_never_ping_anyone()
    {
        string payload = DiscordAlertMessage.Payload(new[]
        {
            DiscordAlertMessage.Build(new AlertNotice(AlertEvents.UnreadableFile, AlertNoticeKind.Occurred, "RADIO", new[] { "Fichier @everyone <@123456> <@&789> @here.mp3" }, 1, At, At), new AlertStationInfo("RADIO", "Radio @everyone", Paris)),
        });
        var root = JsonDocument.Parse(payload).RootElement;
        root.GetProperty("allowed_mentions").GetProperty("parse").GetArrayLength().Should().Be(0);
        root.GetProperty("username").GetString().Should().Be("Radio Playout");
        payload.Should().NotContain("@everyone").And.NotContain("@here").And.NotContain("<@123456>").And.NotContain("<@&789>");
    }

    [Theory]
    [InlineData("Fichier illisible : /srv/audio/musique/Mes titres/Artiste - Titre.mp3", "Fichier illisible : Artiste - Titre.mp3")]
    [InlineData("Fichier illisible : /srv/audio/L'été 2026/a.mp3", "Fichier illisible : a.mp3")]
    [InlineData("Voix pendant « Titre » : fichier manquant (/var/lib/radio/vt/RADIO/voix 12.wav) ; l'élément passe sans elle.", "Voix pendant « Titre » : fichier manquant (voix 12.wav) ; l'élément passe sans elle.")]
    [InlineData("Voix pendant « Titre » pas prête à son départ (/x/y/z.wav) : l'élément est passé sans elle.", "Voix pendant « Titre » pas prête à son départ (z.wav) : l'élément est passé sans elle.")]
    [InlineData(@"Fichier illisible : D:\Audio\Mes titres\b.flac", "Fichier illisible : b.flac")]
    [InlineData(@"Fichier illisible : \\nas01\audio\c.mp3", "Fichier illisible : c.mp3")]
    [InlineData("Stereo Tool introuvable (/opt/stereotool/stereo_tool_cmd)", "Stereo Tool introuvable (stereo_tool_cmd)")]
    [InlineData("connexion à icecast://source:motdepasse@flux.interne:8000/live refusée", "connexion à [adresse masquée] refusée")]
    [InlineData("voir https://intranet.exemple/a?b=c ici", "voir [adresse masquée] ici")]
    [InlineData("hôte 10.0.12.5:3306 injoignable", "hôte [adresse masquée] injoignable")]
    [InlineData("Planifiée jusqu'au jeu 12/11 à 14:00 (3,2 j)", "Planifiée jusqu'au jeu 12/11 à 14:00 (3,2 j)")]
    [InlineData("Sortie « web/hd » coupée", "Sortie « web/hd » coupée")]
    [InlineData("Version 1.2.3 et et/ou", "Version 1.2.3 et et/ou")]
    public void Internal_paths_and_addresses_never_leave_the_server(string text, string expected)
        => AlertText.Clean(text).Should().Be(expected);

    [Fact]
    public void Text_is_bounded_under_the_discord_limits_and_control_characters_are_removed()
    {
        AlertText.Clean(new string('x', 5000), 900).Length.Should().Be(900);
        AlertText.Clean("a\u0007b\r\nc").Should().Be("ab\nc");
        AlertText.Clean(null).Should().BeEmpty();
        var embed = DiscordAlertMessage.Build(new AlertNotice(AlertEvents.OutputDown, AlertNoticeKind.Update, "RADIO", Enumerable.Repeat(new string('y', 2000), 5).ToArray(), 3, At, At), new AlertStationInfo("RADIO", new string('n', 500), Paris));
        embed.Title.Length.Should().BeLessThanOrEqualTo(256);
        embed.Description!.Length.Should().BeLessThanOrEqualTo(4096);
        embed.Fields.Should().OnlyContain(f => f.Value.Length <= 1024 && f.Name.Length <= 256);
        embed.Size.Should().BeLessThan(DiscordAlertMessage.MaxMessageSize, "un embed seul tient toujours dans un message");
    }

    [Fact]
    public void A_server_wide_event_names_no_station_and_a_test_looks_like_a_test()
    {
        var e = EmbedFor(new AlertNotice(AlertEvents.ServerStarted, AlertNoticeKind.Occurred, null, new[] { "Serveur démarré, version 1.0.0. 3 station(s) à l'antenne." }, 1, At, At), null);
        Field(e, "Station").Should().Be("Tout le serveur");
        Field(e, "Heure (UTC)").Should().Be("05/11/2026 12:34:56");

        var test = JsonDocument.Parse(DiscordAlertMessage.TestPayload("Salon technique", At)).RootElement;
        test.GetProperty("allowed_mentions").GetProperty("parse").GetArrayLength().Should().Be(0);
        test.GetProperty("embeds")[0].GetProperty("title").GetString().Should().Be("Test d'alerte");
    }
}
