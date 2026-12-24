using FluentAssertions;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Contracts;

/// <summary>
/// Regles et phrases du retrait groupe de lignes du log (contrat 1.32), communes au serveur, au poste et a sa demonstration : chaque
/// ligne jugee seule, dans un ordre fixe (heure chargee, ecran pub, passee, voix enregistree) ; une confirmation qui dit combien, lesquelles, dans
/// quelles heures, et ce qui ne partira pas.
/// </summary>
public sealed class LogBulkRemovalTests
{
    private static readonly DateTime Now = new(2026, 11, 17, 13, 30, 0, DateTimeKind.Utc);

    private static LogEntryDto Line(ItemKind kind = ItemKind.Music, DateTime? at = null, int? screen = null, VoiceOverlayDto? overlay = null, int? slotMs = null, long? media = 5)
        => new(1, Now.AddHours(1), 0, media, kind, "Titre", "Artiste", "/m/1.flac", 200_000, new CuePointsDto(0, 200_000, null, null, null, null, null, 0), 0, null,
            at ?? Now.AddHours(1), 200_000, null, null, 0, screen, screen is null ? null : "Écran", overlay, null, slotMs);

    [Fact]
    public void Each_line_is_judged_alone_in_a_fixed_order()
    {
        LogBulkRemoval.FirstContractMinor.Should().Be(32);
        ContractVersion.Minor.Should().BeGreaterThanOrEqualTo(LogBulkRemoval.FirstContractMinor);
        LogBulkRemoval.Refusal(Line(), 0, Now).Should().BeNull("titre à venir d'une heure planifiée");
        LogBulkRemoval.Refusal(Line(), 1, Now).Should().Be(LogBulkRemoval.KeptLoaded);
        LogBulkRemoval.Refusal(Line(screen: 3), 0, Now).Should().Be(LogBulkRemoval.KeptScreen);
        LogBulkRemoval.Refusal(Line(at: Now), 0, Now).Should().Be(LogBulkRemoval.KeptPast, "commencée à l'instant : elle ne part plus");
        LogBulkRemoval.Refusal(Line(at: Now.AddSeconds(1)), 0, Now).Should().BeNull();
        LogBulkRemoval.Refusal(Line(ItemKind.Voicetrack), 0, Now).Should().Be(LogBulkRemoval.KeptVoice);
        LogBulkRemoval.Refusal(Line(ItemKind.Voicetrack, slotMs: 20_000), 0, Now).Should().Be(LogBulkRemoval.KeptVoice, "emplacement rempli : la voix est enregistrée");
        LogBulkRemoval.Refusal(Line(ItemKind.Voicetrack, slotMs: 20_000, media: null), 0, Now).Should().BeNull("emplacement encore vide : rien d'enregistré");
        var overlay = new VoiceOverlayDto(9, "/vt/v.wav", "Voix", 5000, 0, 5000, 1000, -8, 300, 600, 0);
        LogBulkRemoval.Refusal(Line(overlay: overlay), 0, Now).Should().Be(LogBulkRemoval.KeptVoice, "voix posée pendant la ligne");
        // L'ordre : la raison la plus forte est dite.
        LogBulkRemoval.Refusal(Line(ItemKind.Voicetrack, at: Now.AddMinutes(-5), screen: 2), 1, Now).Should().Be(LogBulkRemoval.KeptLoaded);
        LogBulkRemoval.Refusal(Line(ItemKind.Voicetrack, at: Now.AddMinutes(-5)), 0, Now).Should().Be(LogBulkRemoval.KeptPast);
    }

    [Fact]
    public void The_confirmation_says_how_many_which_and_in_which_hours()
    {
        LogBulkRemoval.Question(1, new[] { "14:00" }).Should().Be("Retirer 1 ligne de l'heure 14:00 ?");
        LogBulkRemoval.Detail(new (string, IReadOnlyList<string>)[] { ("14:00", new[] { "A", "B" }) }, Array.Empty<(string, string, string)>())
            .Should().StartWith("Elles quittent le log. Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe").And.NotContain("une seule fois");
        LogBulkRemoval.Question(5, new[] { "14:00" }).Should().Be("Retirer 5 lignes de l'heure 14:00 ?");
        LogBulkRemoval.Question(7, new[] { "14:00", "15:00", "16:00" }).Should().Be("Retirer 7 lignes des heures 14:00, 15:00 et 16:00 ?");

        var detail = LogBulkRemoval.Detail(
            new (string, IReadOnlyList<string>)[] { ("14:00", new[] { "A — 1", "B — 2", "C — 3", "D — 4", "E — 5", "F — 6" }), ("15:00", new[] { "G — 7" }) },
            new[] { ("14:00", "H — 8", LogBulkRemoval.KeptPast), ("15:00", "Voix", LogBulkRemoval.KeptVoice) });
        detail.Should().Be("Elles quittent le log, une écriture par heure. Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe ; une heure fixe portée par une ligne retirée passe à la ligne suivante. "
            + "14:00 : « A — 1 », « B — 2 », « C — 3 », « D — 4 » et 2 autres ; 15:00 : « G — 7 ». "
            + "2 lignes ne seront pas retirées. Déjà passée : « H — 8 » (14:00). Voix enregistrée (elle se retire seule) : « Voix » (15:00).");
        LogBulkRemoval.KeptSentence(new[] { ("", "X", LogBulkRemoval.KeptUnknown) }, done: true)
            .Should().Be("1 ligne n'a pas été retirée. Introuvable (déjà retirée, ou heure régénérée) : « X ».");
        LogBulkRemoval.KeptSentence(Enumerable.Range(1, 6).Select(i => ("14:00", $"L{i}", LogBulkRemoval.KeptPast)).ToList())
            .Should().Be("6 lignes ne seront pas retirées. Déjà passée : « L1 » (14:00), « L2 » (14:00), « L3 » (14:00), « L4 » (14:00) et 2 autres.");
    }
}
