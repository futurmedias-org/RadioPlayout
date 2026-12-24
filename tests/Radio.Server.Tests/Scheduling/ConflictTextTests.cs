using FluentAssertions;
using Radio.Contracts;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>Vocabulaire des conflits (contrat partage) : chaque nature a un libelle, une explication et un conseil ; gravites en mots ; resumes.</summary>
public sealed class ConflictTextTests
{
    [Fact]
    public void Catalogue_covers_every_conflict_kind_and_severity()
    {
        foreach (var kind in Enum.GetValues<ScheduleConflictKind>())
        {
            ScheduleConflictText.Catalogue.Should().Contain(e => e.Kind == kind, "la nature {0} doit etre expliquee a l'operateur", kind);
            foreach (var severity in Enum.GetValues<ConflictSeverity>())
            {
                ScheduleConflictText.Label(kind, severity).Should().NotBeNullOrWhiteSpace().And.NotBe(kind.ToString(), "un libelle en francais, jamais le nom technique");
                ScheduleConflictText.Explanation(kind, severity).Should().EndWith(".");
                ScheduleConflictText.DefaultAdvice(kind, severity).Should().EndWith(".");
            }
        }
        ScheduleConflictText.Catalogue.Select(e => (e.Kind, e.Severity)).Should().OnlyHaveUniqueItems();
        ScheduleConflictText.Catalogue.Select(e => e.Label).Should().OnlyHaveUniqueItems("deux entrees ne portent pas le meme nom");
    }

    [Fact]
    public void Labels_follow_the_operator_vocabulary()
    {
        ScheduleConflictText.Label(ScheduleConflictKind.NoClock, ConflictSeverity.Error).Should().Be("Aucune horloge");
        ScheduleConflictText.Label(ScheduleConflictKind.EmptySource, ConflictSeverity.Error).Should().Be("Catégorie vide");
        ScheduleConflictText.Label(ScheduleConflictKind.EmptySource, ConflictSeverity.Info).Should().Be("Écran sans campagne");
        ScheduleConflictText.Label(ScheduleConflictKind.NoCandidate, ConflictSeverity.Error).Should().Be("Aucun titre possible");
        ScheduleConflictText.Label(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning).Should().Be("Rotation assouplie");
        ScheduleConflictText.Label(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Error).Should().Be("Règles ignorées");
        ScheduleConflictText.Label(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info).Should().Be("Écart accepté");
        ScheduleConflictText.Label(ScheduleConflictKind.HourOverrun, ConflictSeverity.Warning).Should().Be("Heure trop longue");
        ScheduleConflictText.Label(ScheduleConflictKind.HourOverrun, ConflictSeverity.Info).Should().Be("Heure trop longue", "a defaut de variante, la premiere entree de la nature");
        ScheduleConflictText.Label(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error).Should().Be("Heure trop courte");
        ScheduleConflictText.Label(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Warning).Should().Be("Écran incomplet");
        ScheduleConflictText.Label(ScheduleConflictKind.MarkerOverrun, ConflictSeverity.Warning).Should().Be("Débordement sur un repère");
        ScheduleConflictText.Label(ScheduleConflictKind.MarkerGap, ConflictSeverity.Error).Should().Be("Trou avant un repère");
        ScheduleConflictText.Label(ScheduleConflictKind.MissingFile, ConflictSeverity.Error).Should().Be("Fichier manquant");
        ScheduleConflictText.Label(ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error).Should().Be("Élément indisponible");
        ScheduleConflictText.Label(ScheduleConflictKind.HourLocked, ConflictSeverity.Warning).Should().Be("Heure déjà à l'antenne");
        ScheduleConflictText.Label(ScheduleConflictKind.HourLocked, ConflictSeverity.Info).Should().Be("Heure conservée");
        ScheduleConflictText.Label(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info).Should().Be("Modifiée à la main");
        ScheduleConflictText.Label(ScheduleConflictKind.ScreenFull, ConflictSeverity.Warning).Should().Be("Écran plein");

        ScheduleConflictText.SeverityLabel(ConflictSeverity.Error).Should().Be("À CORRIGER");
        ScheduleConflictText.SeverityLabel(ConflictSeverity.Warning).Should().Be("À VÉRIFIER");
        ScheduleConflictText.SeverityLabel(ConflictSeverity.Info).Should().Be("INFO");
        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.NoClock).Should().Contain("GRILLE");
        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info).Should().Be("Rien à faire.");
        ScheduleConflictText.Explanation(ScheduleConflictKind.MarkerGap).Should().Contain("silence");
    }

    [Fact]
    public void Counts_summary_and_describe_never_say_errors_or_warnings()
    {
        ScheduleConflictText.Counts(0, 0).Should().BeEmpty();
        ScheduleConflictText.Counts(2, 0).Should().Be("2 à corriger");
        ScheduleConflictText.Counts(0, 1).Should().Be("1 à vérifier");
        ScheduleConflictText.Counts(2, 5).Should().Be("2 à corriger · 5 à vérifier");
        ScheduleConflictText.Summary(0, 0).Should().Be("rien à corriger");
        ScheduleConflictText.Summary(1, 1).Should().Be("1 problème à corriger · 1 point à vérifier");
        ScheduleConflictText.Summary(2, 5).Should().Be("2 problèmes à corriger · 5 points à vérifier");

        var none = Array.Empty<ScheduleConflictDto>();
        var t = new DateTime(2026, 9, 21, 0, 0, 0, DateTimeKind.Utc);
        var conflicts = new List<ScheduleConflictDto>();
        for (int i = 0; i < 2; i++) conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error, t, null, "x"));
        for (int i = 0; i < 5; i++) conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, t, i, "y"));
        conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info, t, 9, "z"));
        ScheduleConflictText.Describe(new GenerationReportDto(1, t, t.AddDays(1), 24, 0, 933, conflicts, 1.234)).Should().Be("24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1,2 s");
        ScheduleConflictText.Describe(new GenerationReportDto(1, t, t.AddHours(2), 1, 1, 12, none, 0.31)).Should().Be("1 heure générée, 12 éléments · rien à corriger · 1 heure ignorée · 0,3 s");
        ScheduleConflictText.Describe(new GenerationReportDto(1, t, t.AddHours(2), 0, 2, 0, none, 0.05)).Should().Be("Aucune heure générée, 0 éléments · rien à corriger · 2 heures ignorées · 0,1 s");
    }

    [Fact]
    public void Conflict_dto_keeps_json_compatibility_with_older_peers()
    {
        var dto = new ScheduleConflictDto(ScheduleConflictKind.MarkerGap, ConflictSeverity.Error, new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc), 3, "phrase", "conseil", "détail");
        var json = System.Text.Json.JsonSerializer.Serialize(dto);
        json.Should().Contain("\"Advice\":\"conseil\"").And.Contain("\"Detail\":");
        System.Text.Json.JsonSerializer.Deserialize<ScheduleConflictDto>(json).Should().Be(dto, "aller-retour complet, accents compris");
        // Un ancien serveur n'ecrit ni Advice ni Detail : le client lit quand meme et le catalogue fournit le conseil.
        var old = System.Text.Json.JsonSerializer.Deserialize<ScheduleConflictDto>("{\"Kind\":7,\"Severity\":2,\"HourStartUtc\":\"2026-09-21T10:00:00Z\",\"Position\":3,\"Message\":\"phrase\"}")!;
        old.Advice.Should().BeNull();
        old.Detail.Should().BeNull();
        old.Kind.Should().Be(ScheduleConflictKind.MarkerGap);
        // Un ancien client recoit une nature qu'il ne connait pas (valeur numerique) sans casser la lecture.
        var unknown = System.Text.Json.JsonSerializer.Deserialize<ScheduleConflictDto>("{\"Kind\":12,\"Severity\":1,\"HourStartUtc\":\"2026-09-21T10:00:00Z\",\"Position\":null,\"Message\":\"m\",\"Advice\":null,\"Detail\":null}")!;
        unknown.Kind.Should().Be(ScheduleConflictKind.ScreenFull);
    }
}
