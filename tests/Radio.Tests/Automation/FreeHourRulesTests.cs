using FluentAssertions;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Regles partagees de l'heure libre (contrat 1.29) : le compte des lignes de l'heure suivante qui ne passent pas (le chargeur
/// d'antenne et le bandeau du poste utilisent la meme regle), la duree affichee et les phrases pour l'operateur.
/// </summary>
public sealed class FreeHourRulesTests
{
    private static readonly DateTime Y = new(2026, 11, 11, 20, 0, 0, DateTimeKind.Utc);

    /// <summary>Top 8 s, jingle 30 s, titre 177 s, titre 200 s.</summary>
    private static readonly (DateTime, int)[] Hour =
    {
        (Y, 8_000), (Y.AddSeconds(8), 30_000), (Y.AddSeconds(38), 177_000), (Y.AddSeconds(215), 200_000),
    };

    [Theory]
    [InlineData(0, 0)]      // a l'heure : rien ne saute
    [InlineData(4, 0)]      // pendant le top : le top part, sans son heure fixe
    [InlineData(8, 1)]      // pile a la fin du top : le jingle part
    [InlineData(200, 2)]    // 21:03:20 : le titre prevu a cet instant (parti a +00:38) part, le top et le jingle sautent
    [InlineData(215, 3)]
    [InlineData(414, 3)]    // pendant le dernier titre
    [InlineData(415, 4)]    // fin du dernier titre : toute l'heure est couverte
    [InlineData(4000, 4)]
    public void The_lines_whose_next_should_already_have_started_do_not_pass(int seconds, int expected)
        => FreeHourRules.ExpiredCount(Hour, Y.AddSeconds(seconds)).Should().Be(expected);

    [Fact]
    public void An_empty_hour_and_lines_without_length_are_handled()
    {
        FreeHourRules.ExpiredCount(Array.Empty<(DateTime, int)>(), Y).Should().Be(0);
        FreeHourRules.ExpiredCount(new[] { (Y, 0) }, Y).Should().Be(1, "une ligne sans duree est finie des son depart");
        FreeHourRules.ExpiredCount(new[] { (Y, -5) }, Y.AddSeconds(-1)).Should().Be(0);
    }

    [Theory]
    [InlineData(3_800, "63:20")]
    [InlineData(3_480, "58:00")]
    [InlineData(7_355, "122:35")]
    [InlineData(59.6, "1:00")]
    public void The_length_reads_in_minutes_and_seconds(double seconds, string expected)
        => FreeHourRules.Length(TimeSpan.FromSeconds(seconds)).Should().Be(expected);

    [Fact]
    public void The_sentences_say_what_will_happen_in_the_operator_s_words()
    {
        FreeHourRules.Overrun(TimeSpan.FromSeconds(3800), "21:03:20").Should()
            .Be("Heure libre : elle dure 63:20 et passera en entier. L'heure suivante reprendra à 21:03:20, sur ce qui est prévu à cet instant.");
        var length = TimeSpan.FromSeconds(3800);
        FreeHourRules.Banner(length, "21 h", "21:03:20", "Artiste — Titre", new[] { "Top", "Jingle" }, 14).Should()
            .Be("Heure libre : elle dure 63:20 et passera en entier. L'heure de 21 h reprendra à 21:03:20 sur « Artiste — Titre » ; 2 lignes de 21 h ne passeront pas (« Top », « Jingle »).");
        FreeHourRules.Banner(length, "21 h", "21:03:20", "Titre", new[] { "Top" }, 14).Should().EndWith("; 1 ligne de 21 h ne passera pas (« Top »).");
        FreeHourRules.Banner(length, "21 h", "21:03:20", "Titre", new[] { "A", "B", "C", "D", "E", "F" }, 14).Should().EndWith("6 lignes de 21 h ne passeront pas (« A », « B », « C », « D », 2 autres).");
        FreeHourRules.Banner(length, "21 h", "21:03:20", null, Array.Empty<string>(), 0).Should().EndWith("L'heure de 21 h reprendra à 21:03:20.", "heure suivante pas encore generee");
        FreeHourRules.Banner(TimeSpan.FromMinutes(58), "21 h", null, null, Array.Empty<string>(), 14).Should()
            .Be("Heure libre : elle dure 58:00 et passera en entier. L'heure de 21 h partira à son heure.");
        FreeHourRules.Banner(length, "21 h", "21:03:20", null, new[] { "A", "B" }, 2).Should().EndWith("Elle couvre toute l'heure de 21 h : aucune de ses 2 lignes ne passera.");
        FreeHourRules.Banner(length, "21 h", "21:03:20", null, Array.Empty<string>(), 9, nextFree: true).Should().EndWith("L'heure de 21 h, libre elle aussi, partira à la suite, à 21:03:20, en entier.");
        FreeHourRules.FirstContractMinor.Should().BeLessThanOrEqualTo(ContractVersion.Minor);
    }
}
