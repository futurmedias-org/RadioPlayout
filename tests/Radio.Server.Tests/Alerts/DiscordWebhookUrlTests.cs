using FluentAssertions;
using Radio.Server.Core.Alerts;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Alerts;

/// <summary>Validation stricte des adresses (ADR-0053) : c'est elle qui empeche de faire appeler une adresse interne au serveur. Aucun appel reseau ici.</summary>
public sealed class DiscordWebhookUrlTests
{
    private const string Path = "/api/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789";

    [Theory]
    [InlineData("discord.com")]
    [InlineData("discordapp.com")]
    [InlineData("ptb.discord.com")]
    [InlineData("canary.discord.com")]
    [InlineData("ptb.discordapp.com")]
    [InlineData("canary.discordapp.com")]
    public void Official_hosts_are_accepted(string host)
    {
        DiscordWebhookUrl.TryParse("https://" + host + Path, out var url).Should().BeTrue();
        url!.Secret.Should().Be("https://" + host + Path);
    }

    [Fact]
    public void The_canonical_form_ignores_case_of_host_spaces_and_final_slash()
    {
        DiscordWebhookUrl.TryParse("  HTTPS://Discord.COM" + Path + "/ \n", out var url).Should().BeTrue();
        url!.Secret.Should().Be("https://discord.com" + Path);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("   ")]
    [InlineData("discord.com" + Path)]
    // Pas de https
    [InlineData("http://discord.com" + Path)]
    [InlineData("ftp://discord.com" + Path)]
    [InlineData("//discord.com" + Path)]
    // Adresses internes
    [InlineData("https://127.0.0.1" + Path)]
    [InlineData("https://localhost" + Path)]
    [InlineData("https://[::1]" + Path)]
    [InlineData("https://10.0.0.5" + Path)]
    [InlineData("https://192.168.1.1" + Path)]
    [InlineData("https://169.254.169.254/latest/meta-data/")]
    [InlineData("https://radio-mariadb:3306" + Path)]
    // Autres hotes, ressemblances
    [InlineData("https://example.org" + Path)]
    [InlineData("https://discord.com.example.org" + Path)]
    [InlineData("https://example-discord.com" + Path)]
    [InlineData("https://notdiscord.com" + Path)]
    [InlineData("https://www.discord.com" + Path)]
    [InlineData("https://discord.gg" + Path)]
    [InlineData("https://ptb.canary.discord.com" + Path)]
    [InlineData("https://discord.com." + Path)]
    [InlineData("https://dіscord.com" + Path)] // « i » cyrillique
    [InlineData("https://xn--dscord-3ve.com" + Path)]
    // Identifiants, port, autre hote cache derriere un arobase ou une barre oblique inverse
    [InlineData("https://discord.com@example.org" + Path)]
    [InlineData("https://user:pass@discord.com" + Path)]
    [InlineData("https://example.org#@discord.com" + Path)]
    [InlineData("https://example.org\\@discord.com" + Path)]
    [InlineData("https:\\\\discord.com" + Path)]
    [InlineData("https://discord.com:443" + Path)]
    [InlineData("https://discord.com:8443" + Path)]
    // Autre chemin, traversee, requete, fragment
    [InlineData("https://discord.com/")]
    [InlineData("https://discord.com/api/webhooks/")]
    [InlineData("https://discord.com/api/webhooks/112233445566778899")]
    [InlineData("https://discord.com/api/v10/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789")]
    [InlineData("https://discord.com/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789")]
    [InlineData("https://discord.com/api/webhooks/../../../etc/passwd")]
    [InlineData("https://discord.com/api/webhooks/112233445566778899/../../users/@me")]
    [InlineData("https://discord.com/api/webhooks/abcdef/jeton-secret_DE-TEST-0123456789")]
    [InlineData("https://discord.com/api/webhooks/112233445566778899/court")]
    [InlineData("https://discord.com" + Path + "/slack")]
    [InlineData("https://discord.com" + Path + "/github")]
    [InlineData("https://discord.com" + Path + "?wait=true")]
    [InlineData("https://discord.com" + Path + "#fragment")]
    [InlineData("https://discord.com/api/webhooks/112233445566778899/jeton%2F..%2F..%2Fsecret")]
    [InlineData("https://discord.com" + Path + "\r\nHost: example.org")]
    public void Anything_else_is_refused(string? text)
    {
        DiscordWebhookUrl.TryParse(text, out var url).Should().BeFalse();
        url.Should().BeNull();
    }

    [Fact]
    public void An_oversized_address_is_refused()
        => DiscordWebhookUrl.TryParse("https://discord.com/api/webhooks/1234567/" + new string('a', 600), out _).Should().BeFalse();

    [Fact]
    public void The_masked_form_never_shows_the_token_even_by_accident()
    {
        DiscordWebhookUrl.TryParse("https://discord.com" + Path, out var url).Should().BeTrue();
        url!.Masked.Should().Be("https://discord.com/api/webhooks/…8899/••••••");
        url.ToString().Should().Be(url.Masked).And.NotContain("jeton");
        $"{url}".Should().NotContain("jeton");
    }

    [Fact]
    public void An_invalid_stored_address_is_never_copied_back()
        => DiscordWebhookUrl.Mask("http://adresse-interne:8080/secret").Should().Be("adresse non valide");

    [Fact]
    public void The_catalog_has_unique_stable_keys_and_every_episode_says_how_it_ends()
    {
        AlertEvents.All.Select(e => e.Key).Should().OnlyHaveUniqueItems().And.OnlyContain(k => k.All(c => char.IsAsciiLetterLower(c) || c == '-'));
        AlertEvents.All.Select(e => e.Key).Should().Contain(new[] { "silence", "station-panne", "station-arret", "sortie", "traitement", "fichier", "generation", "horizon", "demarrage" });
        AlertEvents.All.Should().OnlyContain(e => e.Label.Length > 0 && e.Help.Length > 0);
        AlertEvents.Find("silence").Should().BeSameAs(AlertEvents.Silence);
        AlertEvents.Find("inconnu").Should().BeNull();
        AlertEvents.Silence.HasEnd.Should().BeTrue();
        AlertEvents.UnreadableFile.HasEnd.Should().BeFalse();
    }

    [Fact]
    public void A_webhook_filters_by_station_event_and_severity()
    {
        var rule = new AlertRule(new HashSet<string>(new[] { "RADIO" }, StringComparer.OrdinalIgnoreCase), new HashSet<string> { "silence", "fichier" }, AlertSeverity.Critical, TimeSpan.FromMinutes(5));
        rule.Matches(AlertEvents.Silence, "RADIO").Should().BeTrue();
        rule.Matches(AlertEvents.Silence, "radio").Should().BeTrue("casse ignoree, comme partout pour les codes");
        rule.Matches(AlertEvents.Silence, "AUTRE").Should().BeFalse("autre station");
        rule.Matches(AlertEvents.OutputDown, "RADIO").Should().BeFalse("evenement non coche, meme critique");
        rule.Matches(AlertEvents.UnreadableFile, "RADIO").Should().BeFalse("coche mais sous la gravite minimale");

        var all = rule with { Stations = new HashSet<string>(), MinSeverity = AlertSeverity.Info };
        all.Matches(AlertEvents.UnreadableFile, "NIMPORTE").Should().BeTrue("aucune station cochee = toutes");

        var server = rule with { Events = new HashSet<string> { "demarrage" }, MinSeverity = AlertSeverity.Info };
        server.Matches(AlertEvents.ServerStarted, null).Should().BeTrue("un evenement de tout le serveur passe le filtre de stations");
        server.Matches(AlertEvents.ServerStarted, "AUTRE").Should().BeFalse("en mode une station il appartient a la station");
    }
}
