using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Xunit;

namespace Radio.Server.Tests.Security;

/// <summary>
/// Regles des sessions des postes (contrat 1.23) hors serveur : lecture des reglages (RADIO_TOTP_REVERIFY, RADIO_SESSION_REMEMBER), droits gardes pendant que le code du telephone est du,
/// mots de l'ecran.
/// </summary>
public sealed class SessionRulesTests
{
    [Theory]
    [InlineData(null, 120)]
    [InlineData("", 120)]
    [InlineData("2h", 120)]
    [InlineData(" 90m ", 90)]
    [InlineData("1H", 60)]
    [InlineData("1d", 1440)]
    [InlineData("1j", 1440)]
    public void A_reverify_delay_reads_minutes_hours_or_days(string? value, int minutes)
        => SessionService.ParseDuration(value, SessionService.DefaultReverify, SessionService.MinReverify, SessionService.MaxReverify, "RADIO_TOTP_REVERIFY").Should().Be(TimeSpan.FromMinutes(minutes));

    [Theory]
    [InlineData("off")]
    [InlineData("OFF")]
    [InlineData("0")]
    public void Off_turns_it_off(string value)
        => SessionService.ParseDuration(value, SessionService.DefaultReverify, SessionService.MinReverify, SessionService.MaxReverify, "RADIO_TOTP_REVERIFY").Should().BeNull();

    [Theory]
    [InlineData("2")]
    [InlineData("deux heures")]
    [InlineData("2s")]
    [InlineData("-2h")]
    [InlineData("1m")]
    [InlineData("8d")]
    public void A_typo_or_an_out_of_range_value_stops_the_start(string value)
    {
        var parse = () => SessionService.ParseDuration(value, SessionService.DefaultReverify, SessionService.MinReverify, SessionService.MaxReverify, "RADIO_TOTP_REVERIFY");
        parse.Should().Throw<ArgumentException>().WithMessage("RADIO_TOTP_REVERIFY*");
    }

    [Fact]
    public void Remember_me_defaults_to_thirty_days()
        => SessionService.ParseDuration(null, SessionService.DefaultRemember, SessionService.MinRemember, SessionService.MaxRemember, "RADIO_SESSION_REMEMBER").Should().Be(TimeSpan.FromDays(30));

    [Fact]
    public void While_the_code_is_due_a_session_keeps_exactly_its_reads_station_by_station_never_more()
    {
        var access = new AccountAccess(true, false, new[]
        {
            new PermissionRuleDto("antenne.*"), new PermissionRuleDto("mediatheque.*"), new PermissionRuleDto(Perm.ComptesVoir),
            new PermissionRuleDto(Perm.MediathequeEcouter, "B", Deny: true), new PermissionRuleDto(Perm.CartwallVoir, "A"),
        });
        var kept = access.Within(Perm.KeptWhileCodeDue);
        kept.Can(Perm.AntenneVoir, "A").Should().BeTrue();
        kept.Can(Perm.MediathequeEcouter, "A").Should().BeTrue();
        kept.Can(Perm.MediathequeEcouter, "B").Should().BeFalse("un refus par station reste un refus");
        kept.Can(Perm.CartwallVoir, "A").Should().BeTrue("un droit par station reste sur sa station");
        kept.Can(Perm.CartwallVoir, "B").Should().BeFalse();
        kept.Can(Perm.ProgrammationVoir, "A").Should().BeFalse("jamais plus que le compte");
        kept.Can(Perm.AntennePiloter, "A").Should().BeFalse("aucune écriture");
        kept.Can(Perm.AntenneStudio, "A").Should().BeFalse("prendre l'antenne attend le code ; celle qu'il tient continue par son bail");
        kept.Can(Perm.MediathequeAjouter, "A").Should().BeFalse();
        kept.Can(Perm.ComptesVoir).Should().BeFalse();
        kept.CanSeeStation("A").Should().BeTrue("la station reste visible");
        kept.Fingerprint.Should().NotBe(access.Fingerprint, "un poste relié l'apprend par son WebSocket");

        var super = AccountAccess.Super.Within(Perm.KeptWhileCodeDue);
        super.IsSuperAdmin.Should().BeFalse();
        super.Can(Perm.AntenneVoir, "Z").Should().BeTrue();
        super.Can(Perm.AntennePiloter, "Z").Should().BeFalse("super administrateur compris");
        AccountAccess.None.Within(Perm.KeptWhileCodeDue).Can(Perm.AntenneVoir, "A").Should().BeFalse();
        new AccountAccess(false, true, Array.Empty<PermissionRuleDto>()).Within(Perm.KeptWhileCodeDue).Can(Perm.AntenneVoir, "A").Should().BeFalse("compte désactivé");
    }

    [Fact]
    public void Kept_reads_are_reads_only()
    {
        Perm.KeptWhileCodeDue.Should().OnlyContain(p => p.EndsWith(".voir") || p.EndsWith(".ecouter"));
        Perm.KeptWhileCodeDue.Should().NotContain(Perm.AntenneStudio).And.NotContain(Perm.PigesEcouter);
    }

    [Theory]
    [InlineData(120, "toutes les 2 heures")]
    [InlineData(60, "toutes les heures")]
    [InlineData(90, "toutes les 90 minutes")]
    public void The_screen_says_the_delay_in_words(int minutes, string words)
    {
        TotpGuide.Every(minutes).Should().Be(words);
        TotpGuide.ReverifyIntro(minutes).Should().Contain(words).And.Contain("L'antenne continue");
        TotpGuide.ReverifyIntro(null).Should().NotContain("toutes les");
    }
}
