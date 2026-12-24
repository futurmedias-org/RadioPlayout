using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Module unique des formats (regle T2 du socle de la refonte 2026-10) : une seule ecriture par sorte de temps, quelle que soit la
/// fenetre et la langue de la machine ; libelle d'element sans tiret orphelin (T7).
/// </summary>
public sealed class TimeTextTests
{
    private static TimeSpan S(double seconds) => TimeSpan.FromMilliseconds(Math.Round(seconds * 1000));

    // ------------------------------------------------------------------ heure du jour

    [Fact]
    public void Time_of_day_is_24_hours_with_seconds()
    {
        TimeText.TimeOfDay(new DateTime(2026, 10, 1, 13, 21, 0)).Should().Be("13:21:00");
        TimeText.TimeOfDay(new DateTime(2026, 10, 1, 0, 5, 9)).Should().Be("00:05:09");
        TimeText.TimeOfDay(new DateTimeOffset(2026, 10, 1, 23, 59, 59, TimeSpan.FromHours(2))).Should().Be("23:59:59");
        TimeText.TimeOfDay(new TimeSpan(13, 21, 0)).Should().Be("13:21:00");
        TimeText.TimeOfDay(new TimeSpan(1, 2, 0, 3)).Should().Be("02:00:03", "au-dela de 24 h l'heure repart de minuit");
        TimeText.HourMinute(new DateTime(2026, 10, 1, 16, 0, 0)).Should().Be("16:00");
    }

    [Fact]
    public void Day_formats_are_french_whatever_the_machine_language()
    {
        var thursday = new DateTime(2026, 10, 1, 13, 21, 7);
        TimeText.Day(thursday).Should().Be("jeu. 01/10");
        TimeText.DayAndTime(thursday).Should().Be("jeu. 01/10/2026 13:21:07", "l'heure de passage n'est jamais separee de sa date");
    }

    // ------------------------------------------------------------------ durees

    [Theory]
    [InlineData(0, "0:00")]
    [InlineData(7, "0:07")]
    [InlineData(194, "3:14")]
    [InlineData(194.9, "3:14")]
    [InlineData(599, "9:59")]
    [InlineData(600, "10:00")]
    [InlineData(3599, "59:59")]
    [InlineData(3600, "1:00:00")]
    [InlineData(3770, "1:02:50")]
    [InlineData(36_000, "10:00:00")]
    public void Duration_has_no_leading_zero_and_goes_to_hours_after_sixty_minutes(double seconds, string expected)
    {
        TimeText.Duration(S(seconds)).Should().Be(expected);
        TimeText.Duration((long)Math.Round(seconds * 1000)).Should().Be(expected);
    }

    [Fact]
    public void Duration_never_writes_a_zero_padded_minute()
    {
        for (int s = 0; s < 7200; s += 7) TimeText.Duration(TimeSpan.FromSeconds(s)).Should().NotMatchRegex("^0[0-9]", $"{s} s : jamais « 03:14 »").And.MatchRegex(@"^\d{1,2}:\d{2}(:\d{2})?$");
        TimeText.Duration(TimeSpan.FromSeconds(-194)).Should().Be("−3:14", "une duree negative porte le vrai signe moins");
        TimeText.Approx(TimeSpan.FromSeconds(190)).Should().Be("≈ 3:10");
    }

    [Theory]
    [InlineData(12, "+0:12")]
    [InlineData(-90, "−1:30")]
    [InlineData(0, "+0:00")]
    [InlineData(-24, "−0:24")]
    [InlineData(3725, "+1:02:05")]
    public void Signed_delta_always_carries_its_sign(double seconds, string expected)
    {
        TimeText.Signed(S(seconds)).Should().Be(expected);
        TimeText.Signed((long)Math.Round(seconds * 1000)).Should().Be(expected);
    }

    [Fact]
    public void The_minus_sign_is_the_typographic_one()
    {
        TimeText.Minus.Should().Be("−");
        TimeText.Signed(TimeSpan.FromSeconds(-1)).Should().StartWith("−").And.NotContain("-");
    }

    // ------------------------------------------------------------------ reste et compte a rebours

    [Theory]
    [InlineData(206.0, "−3:26")]
    [InlineData(183.0, "−3:03")]
    [InlineData(10.0, "−0:10")]
    [InlineData(9.95, "−9.9")]
    [InlineData(7.9, "−7.9")]
    [InlineData(2.9, "−2.9")]
    [InlineData(0.0, "−0.0")]
    [InlineData(-3.0, "−0.0")]
    [InlineData(4000.0, "−1:06:40")]
    public void Remaining_shows_tenths_only_under_ten_seconds(double seconds, string expected)
    {
        TimeText.Remaining(TimeSpan.FromSeconds(seconds)).Should().Be(expected);
        TimeText.Remaining(TimeSpan.FromSeconds(seconds), withSign: false).Should().Be(expected.TrimStart('−'));
    }

    [Theory]
    [InlineData(6.2, "0:07")]
    [InlineData(7.0, "0:07")]
    [InlineData(0.1, "0:01")]
    [InlineData(0.0, "0:00")]
    [InlineData(-1.0, "0:00")]
    [InlineData(65.5, "1:06")]
    public void Countdown_rounds_up_to_the_second(double seconds, string expected)
        => TimeText.Countdown(TimeSpan.FromSeconds(seconds)).Should().Be(expected);

    // ------------------------------------------------------------------ precision (cue et mix)

    [Theory]
    [InlineData(181_000, 1, "3:01.0")]
    [InlineData(500, 1, "0:00.5")]
    [InlineData(155_120, 3, "2:35.120")]
    [InlineData(155_129, 2, "2:35.12")]
    [InlineData(3_723_400, 1, "1:02:03.4")]
    [InlineData(-2_700, 1, "−0:02.7")]
    [InlineData(59_999, 1, "0:59.9")]
    public void Precise_time_is_reserved_to_cue_and_mix_and_never_zero_pads_minutes(long ms, int decimals, string expected)
        => TimeText.Precise(ms, decimals).Should().Be(expected);

    // ------------------------------------------------------------------ unites

    [Fact]
    public void Units_are_written_with_the_french_decimal_comma()
    {
        TimeText.Seconds(3000).Should().Be("3 s", "jamais « 3000 ms » quand on parle en secondes");
        TimeText.Seconds(2800).Should().Be("2,8 s");
        TimeText.Seconds(250, decimals: 2).Should().Be("0,25 s");
        TimeText.Seconds(TimeSpan.FromSeconds(12.04)).Should().Be("12 s");
        TimeText.Seconds(-1500).Should().Be("−1,5 s");
        TimeText.Milliseconds(120).Should().Be("120 ms");
        TimeText.Milliseconds(1500).Should().Be("1500 ms", "aucun separateur de milliers invisible");
        TimeText.Minutes(TimeSpan.FromMinutes(34.9)).Should().Be("34 min");
    }

    [Theory]
    [InlineData(12, "12 s")]
    [InlineData(245, "4 min 05 s")]
    [InlineData(3900, "1 h 05 min")]
    [InlineData(2_203_440, "612 h 04 min")]
    public void Words_spell_a_duration_for_a_sentence(long seconds, string expected)
        => TimeText.Words(TimeSpan.FromSeconds(seconds)).Should().Be(expected);

    // ------------------------------------------------------------------ libelle d'element

    [Theory]
    [InlineData("Angèle", "Bruxelles je t'aime", "Angèle — Bruxelles je t'aime")]
    [InlineData("", "DECRO PUB BIP", "DECRO PUB BIP")]
    [InlineData(null, "Jingle top horaire", "Jingle top horaire")]
    [InlineData("   ", "  Flash  info ", "Flash info")]
    [InlineData("Stromae", "", "Stromae")]
    [InlineData(null, null, "Sans titre")]
    public void Item_label_never_has_an_orphan_dash(string? artist, string? title, string expected)
    {
        TimeText.ItemLabel(artist, title).Should().Be(expected);
        TimeText.ItemLabel(artist, title).Should().NotStartWith("–").And.NotStartWith("—").And.NotStartWith("-").And.NotEndWith("— ");
        TimeText.ItemQuoted(artist, title).Should().Be("« " + expected + " »");
    }

    [Fact]
    public void Formats_do_not_depend_on_the_thread_culture()
    {
        var saved = System.Globalization.CultureInfo.CurrentCulture;
        try
        {
            System.Globalization.CultureInfo.CurrentCulture = System.Globalization.CultureInfo.GetCultureInfo("en-US");
            TimeText.Seconds(2800).Should().Be("2,8 s");
            TimeText.Precise(181_000).Should().Be("3:01.0");
            TimeText.Day(new DateTime(2026, 10, 1)).Should().Be("jeu. 01/10");
        }
        finally { System.Globalization.CultureInfo.CurrentCulture = saved; }
    }

    // ------------------------------------------------------------------ delegation des libelles historiques

    [Fact]
    public void Legacy_labels_delegate_to_the_single_module()
    {
        Labels.Clock(new TimeSpan(0, 3, 5)).Should().Be(TimeText.Duration(new TimeSpan(0, 3, 5))).And.Be("3:05");
        Labels.Clock(TimeSpan.FromSeconds(-90), signed: true).Should().Be("−1:30");
        Labels.ShortClock(TimeSpan.FromSeconds(-43)).Should().Be("0:43");
        Labels.Countdown(TimeSpan.FromSeconds(206)).Should().Be("3:26");
        Labels.Countdown(TimeSpan.FromSeconds(7.9)).Should().Be("7.9");
        Labels.Type(ItemType.Bed).Should().Be("TAPIS");
        Labels.Mode(PlayoutMode.Assist).Should().Be("ASSIST");
    }
}
